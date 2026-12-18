mod worker;

use std::io;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Sender};
use std::thread;

use crate::reports::outcomes::Outcome;

pub use self::worker::worker_main;
use self::worker::{Fresh, UNSTARTABLE_WORKER_REASON, Worker, inspect};
#[cfg(all(test, unix))]
use self::worker::{LOST_FILE_REASON, wait_for_exit};

struct WorkQueue<'a, F> {
    paths: &'a [String],
    next: AtomicUsize,
    only: &'a [String],
    edges: bool,
    sender: Sender<Fresh>,
    start_worker: F,
}

impl<F: Fn() -> io::Result<Worker> + Sync> WorkQueue<'_, F> {
    fn ensure_worker(&self, worker: &mut Option<Worker>) -> bool {
        if worker.is_some() {
            return true;
        }
        if self.next.load(Ordering::Relaxed) >= self.paths.len() {
            return false;
        }
        *worker = (self.start_worker)().ok();
        worker.is_some()
    }

    fn consume(&self, mut worker: Option<Worker>) {
        while self.ensure_worker(&mut worker) {
            let Some(path) = self.paths.get(self.next.fetch_add(1, Ordering::Relaxed)) else {
                return;
            };
            let (outcome, digest) = inspect(&mut worker, path, self.only, self.edges);
            if self.sender.send((path.clone(), outcome, digest)).is_err() {
                return;
            }
        }
    }
}

fn start_workers<F: Fn() -> io::Result<Worker>>(count: usize, start_worker: &F) -> Vec<Worker> {
    let mut workers = Vec::with_capacity(count);
    for _ in 0..count {
        let Ok(worker) = start_worker() else {
            if workers.len() > 1 {
                workers.pop();
            }
            break;
        };
        workers.push(worker);
    }
    workers
}

fn unstartable_results(paths: &[String]) -> Vec<Fresh> {
    paths
        .iter()
        .map(|path| (path.clone(), Outcome::Unchecked(UNSTARTABLE_WORKER_REASON.into()), None))
        .collect()
}

fn spawn_consumer<'a, F>(scope: &'a thread::Scope<'a, '_>, queue: &'a WorkQueue<'a, F>, worker: Worker) -> bool
where
    F: Fn() -> io::Result<Worker> + Sync,
{
    thread::Builder::new()
        .spawn_scoped(scope, || queue.consume(Some(worker)))
        .is_ok()
}

fn spawn_consumers<'a, F>(scope: &'a thread::Scope<'a, '_>, queue: &'a WorkQueue<'a, F>, workers: Vec<Worker>)
where
    F: Fn() -> io::Result<Worker> + Sync,
{
    for worker in workers {
        if !spawn_consumer(scope, queue, worker) {
            break;
        }
    }
}

fn run_pool<F>(queue: &WorkQueue<'_, F>, mut workers: Vec<Worker>) -> usize
where
    F: Fn() -> io::Result<Worker> + Sync,
{
    let first = workers.swap_remove(0);
    thread::scope(|scope| {
        spawn_consumers(scope, queue, workers);
        queue.consume(Some(first));
    });
    queue.next.load(Ordering::Relaxed).min(queue.paths.len())
}

fn inspect_files_with<F>(paths: &[String], jobs: usize, only: &[String], edges: bool, start_worker: F) -> Vec<Fresh>
where
    F: Fn() -> io::Result<Worker> + Sync,
{
    if paths.is_empty() {
        return Vec::new();
    }
    let count = jobs.max(1).min(paths.len());
    let workers = start_workers(count, &start_worker);
    if workers.is_empty() {
        return unstartable_results(paths);
    }
    let (sender, receiver) = mpsc::channel();
    let queue = WorkQueue {
        paths,
        next: AtomicUsize::new(0),
        only,
        edges,
        sender,
        start_worker,
    };
    let claimed = run_pool(&queue, workers);
    drop(queue);
    let mut results: Vec<Fresh> = receiver.into_iter().collect();
    results.extend(unstartable_results(&paths[claimed..]));
    results
}

pub(super) fn inspect_files(paths: &[String], jobs: usize, only: &[String], edges: bool) -> Vec<Fresh> {
    let Ok(exe) = std::env::current_exe() else {
        return unstartable_results(paths);
    };
    inspect_files_with(paths, jobs, only, edges, || {
        Worker::start(Command::new(&exe).arg("--inspect-worker"))
    })
}

#[cfg(all(test, unix))]
mod tests;
