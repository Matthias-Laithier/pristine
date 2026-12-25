mod codec;
mod head_only;
mod queue;
mod threaded;
mod worker;
mod worker_loop;

use std::sync::atomic::AtomicUsize;
use std::{io, process::Command, thread};

use self::codec::WORKER_BIN_ENV;
use self::head_only::{inspect_head_only, partition_head_only};
use self::queue::{WorkQueue, unstartable_results};
use self::worker::{Fresh, Worker};
#[cfg(all(test, unix))]
use self::worker::{LOST_FILE_REASON, UNSTARTABLE_WORKER_REASON, inspect, wait_for_exit};
pub use self::worker_loop::worker_main;

const FILES_PER_WORKER: usize = 16;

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

fn cap_worker_jobs(jobs: usize, file_count: usize) -> usize {
    jobs.min(file_count.div_ceil(FILES_PER_WORKER).max(1))
}

fn inspect_files_with<F: Fn() -> io::Result<Worker> + Sync>(
    paths: &[String],
    jobs: usize,
    only: &[String],
    edges: bool,
    start_worker: F,
) -> Vec<Fresh> {
    let count = jobs.max(1).min(paths.len());
    let workers = start_workers(count, &start_worker);
    if workers.is_empty() {
        return unstartable_results(paths);
    }
    let queue = WorkQueue {
        paths,
        single_prefix: count.saturating_mul(2),
        next: AtomicUsize::new(0),
        only,
        edges,
        start_worker,
    };
    queue.run(workers)
}

fn inspect_split(
    parseable: &[&String],
    head_only: &[&String],
    jobs: usize,
    only: &[String],
    edges: bool,
    start_bin: impl Fn() -> io::Result<Worker> + Sync,
) -> Vec<Fresh> {
    if parseable.is_empty() {
        return inspect_head_only(head_only, jobs);
    }
    let code: Vec<String> = parseable.iter().map(|path| (*path).clone()).collect();
    let worker_jobs = cap_worker_jobs(jobs, code.len());
    let (mut out, head) = thread::scope(|scope| {
        let handle = scope.spawn(|| inspect_head_only(head_only, jobs));
        (
            inspect_files_with(&code, worker_jobs, only, edges, start_bin),
            handle.join(),
        )
    });
    out.extend(head.unwrap_or_else(|err| std::panic::resume_unwind(err)));
    out
}

pub(super) fn inspect_files(
    paths: &[String],
    jobs: usize,
    only: &[String],
    edges: bool,
    in_process: bool,
) -> Vec<Fresh> {
    if in_process && !paths.is_empty() {
        return threaded::inspect_files(paths, jobs, only, edges);
    }
    let Ok(exe) = std::env::current_exe() else {
        return unstartable_results(paths);
    };
    let start_bin = || Worker::start_binary(Command::new(&exe).arg("--inspect-worker").env(WORKER_BIN_ENV, "1"));
    let (head_only, parseable) = partition_head_only(paths);
    if head_only.is_empty() {
        return inspect_files_with(paths, cap_worker_jobs(jobs, paths.len()), only, edges, start_bin);
    }
    inspect_split(&parseable, &head_only, jobs, only, edges, start_bin)
}

#[cfg(all(test, unix))]
mod batch_tests;
#[cfg(all(test, unix))]
mod tests;
