mod codec;
mod threaded;
mod worker;

use std::io;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Sender};
use std::thread;

use rayon::prelude::*;

use crate::files::classification::skip_reason;
use crate::reports::outcomes::Outcome;
use crate::syntax::Language;

use self::codec::WORKER_BIN_ENV;
pub use self::worker::worker_main;
use self::worker::{Fresh, UNSTARTABLE_WORKER_REASON, Worker, inspect, inspect_batch};
#[cfg(all(test, unix))]
use self::worker::{LOST_FILE_REASON, wait_for_exit};
use super::inspect::inspect_file_impl;
use super::plan::{FactNeeds, FilePlan};

const BATCH_SIZE: usize = 16;
const HEAD_ONLY_PAR_THRESHOLD: usize = 32;

struct WorkQueue<'a, F> {
    paths: &'a [String],
    single_prefix: usize,
    next: AtomicUsize,
    only: &'a [String],
    edges: bool,
    sender: Sender<Fresh>,
    start_worker: F,
}

impl<F: Fn() -> io::Result<Worker> + Sync> WorkQueue<'_, F> {
    fn ensure_worker(&self, worker: &mut Option<Worker>) -> bool {
        if worker.is_none() {
            *worker = (self.start_worker)().ok();
        }
        worker.is_some()
    }

    fn send_one(&self, path: &str, (outcome, digest): (Outcome, Option<[u8; 32]>)) -> bool {
        self.sender.send((path.to_string(), outcome, digest)).is_ok()
    }

    fn claim_batch(&self, is_binary: bool) -> Option<&[String]> {
        let start = self.next.load(Ordering::Relaxed);
        let size = if !is_binary || start < self.single_prefix {
            1
        } else {
            ((self.paths.len() - start) / self.single_prefix.saturating_mul(2).max(1)).clamp(1, BATCH_SIZE)
        };
        let claimed = (start < self.paths.len()).then(|| self.next.fetch_add(size, Ordering::Relaxed))?;
        (claimed < self.paths.len()).then(|| &self.paths[claimed..(claimed + size).min(self.paths.len())])
    }

    fn consume_batch(&self, worker: &mut Option<Worker>, batch: &[String]) -> bool {
        if batch.len() == 1 {
            return self.send_one(&batch[0], inspect(worker, &batch[0], self.only, self.edges));
        }
        if let Some(replies) = inspect_batch(worker, batch, self.only, self.edges) {
            return batch.iter().zip(replies).all(|(p, r)| self.send_one(p, r));
        }
        batch.iter().all(|path| {
            self.ensure_worker(worker);
            self.send_one(path, inspect(worker, path, self.only, self.edges))
        })
    }

    fn consume(&self, mut worker: Option<Worker>) {
        while self.next.load(Ordering::Relaxed) < self.paths.len() && self.ensure_worker(&mut worker) {
            let Some(batch) = self.claim_batch(worker.as_ref().is_some_and(Worker::is_binary)) else {
                return;
            };
            if !self.consume_batch(&mut worker, batch) {
                return;
            }
        }
    }

    fn spawn_one<'a>(&'a self, scope: &'a thread::Scope<'a, '_>, worker: Worker) -> bool {
        thread::Builder::new()
            .spawn_scoped(scope, || self.consume(Some(worker)))
            .is_ok()
    }

    fn run(&self, mut workers: Vec<Worker>) -> usize {
        let first = workers.swap_remove(0);
        thread::scope(|scope| {
            let _ = workers
                .into_iter()
                .try_for_each(|w| self.spawn_one(scope, w).then_some(()));
            self.consume(Some(first));
        });
        self.next.load(Ordering::Relaxed).min(self.paths.len())
    }
}

fn start_workers<F: Fn() -> io::Result<Worker> + Sync>(count: usize, start_worker: &F) -> Vec<Worker> {
    let results = thread::scope(|scope| {
        let handles: Vec<_> = (1..count)
            .map_while(|_| thread::Builder::new().spawn_scoped(scope, start_worker).ok())
            .collect();
        let mut started = if count > 0 { vec![start_worker()] } else { Vec::new() };
        started.extend(handles.into_iter().filter_map(|h| h.join().ok()));
        started
    });
    let mut had_error = false;
    let mut workers: Vec<_> = results
        .into_iter()
        .filter_map(|r| r.inspect_err(|_| had_error = true).ok())
        .collect();
    if had_error && workers.len() > 1 {
        workers.pop();
    }
    workers
}

fn unstartable_results(paths: &[String]) -> Vec<Fresh> {
    paths
        .iter()
        .map(|p| (p.clone(), Outcome::Unchecked(UNSTARTABLE_WORKER_REASON.into()), None))
        .collect()
}

fn inspect_files_with<F: Fn() -> io::Result<Worker> + Sync>(
    paths: &[String],
    jobs: usize,
    only: &[String],
    edges: bool,
    start: F,
) -> Vec<Fresh> {
    let count = jobs.max(1).min(paths.len());
    let workers = start_workers(count, &start);
    if workers.is_empty() {
        return unstartable_results(paths);
    }
    let (sender, receiver) = mpsc::channel();
    let queue = WorkQueue {
        paths,
        single_prefix: count.saturating_mul(2),
        next: AtomicUsize::new(0),
        only,
        edges,
        sender,
        start_worker: start,
    };
    let claimed = queue.run(workers);
    drop(queue);
    let mut results: Vec<Fresh> = receiver.into_iter().collect();
    results.extend(unstartable_results(&paths[claimed..]));
    results
}

fn inspect_head_only(h: &[&String]) -> Vec<Fresh> {
    let run = |p: &&String| {
        let (o, d) = inspect_file_impl(p, &mut FilePlan::default(), FactNeeds::all());
        ((*p).clone(), o, d)
    };
    if h.len() >= HEAD_ONLY_PAR_THRESHOLD {
        h.par_iter().map(run).collect()
    } else {
        h.iter().map(run).collect()
    }
}

pub(super) fn inspect_files(paths: &[String], jobs: usize, only: &[String], edges: bool, local: bool) -> Vec<Fresh> {
    if local && !paths.is_empty() {
        return threaded::inspect_files(paths, jobs, only, edges);
    }
    let Ok(exe) = std::env::current_exe() else {
        return unstartable_results(paths);
    };
    let start_bin = || Worker::start_binary(Command::new(&exe).arg("--inspect-worker").env(WORKER_BIN_ENV, "1"));
    let (parseable, head_only): (Vec<&String>, Vec<&String>) = paths
        .iter()
        .partition(|p| Language::from_path(Path::new(p)).is_some() && skip_reason(Path::new(p), b"").is_none());
    if head_only.is_empty() {
        return inspect_files_with(paths, jobs, only, edges, start_bin);
    }
    let code: Vec<String> = parseable.into_iter().cloned().collect();
    if code.is_empty() {
        return inspect_head_only(&head_only);
    }
    let (mut out, head) = thread::scope(|scope| {
        let h = scope.spawn(|| inspect_head_only(&head_only));
        (inspect_files_with(&code, jobs, only, edges, start_bin), h.join())
    });
    out.extend(head.unwrap_or_else(|err| std::panic::resume_unwind(err)));
    out
}

#[cfg(all(test, unix))]
mod tests;
