use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

use super::worker::{Fresh, Reply};
use crate::engine::inspect::inspect_file_impl;
use crate::engine::plan::FilePlan;
use crate::reports::outcomes::Outcome;

const STACK_BYTES: usize = 8 * 1024 * 1024;

fn inspect(path: &str, run: impl FnOnce() -> Reply) -> Fresh {
    let (outcome, digest) = catch_unwind(AssertUnwindSafe(run))
        .unwrap_or_else(|_| (Outcome::Unchecked("file inspection panicked".into()), None));
    (path.to_owned(), outcome, digest)
}

fn drain(paths: &[String], next: &AtomicUsize, only: &[String], edges: bool, capacity: usize) -> Vec<Fresh> {
    let mut plan = FilePlan::default();
    let needs = plan.select(only.to_vec(), edges);
    let mut results = Vec::with_capacity(capacity);
    while let Some(path) = paths.get(next.fetch_add(1, Ordering::Relaxed)) {
        results.push(inspect(path, || inspect_file_impl(path, &mut plan, needs)));
    }
    results
}

pub(super) fn inspect_files(paths: &[String], jobs: usize, only: &[String], edges: bool) -> Vec<Fresh> {
    let workers = jobs.max(1).min(paths.len());
    let per_worker = paths.len().div_ceil(workers);
    let next = AtomicUsize::new(0);
    thread::scope(|scope| {
        let consume = || drain(paths, &next, only, edges, per_worker);
        let handles: Vec<_> = (1..workers)
            .map_while(|_| {
                thread::Builder::new()
                    .stack_size(STACK_BYTES)
                    .spawn_scoped(scope, consume)
                    .ok()
            })
            .collect();
        let mut results = consume();
        results.reserve(paths.len().saturating_sub(results.len()));
        for handle in handles {
            results.extend(join(handle));
        }
        results
    })
}

fn join(handle: thread::ScopedJoinHandle<'_, Vec<Fresh>>) -> Vec<Fresh> {
    handle.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panic_leaves_the_file_unchecked_without_a_cache_digest() {
        let (path, outcome, digest) = inspect("broken.ts", || panic!("synthetic failure"));
        assert_eq!(path, "broken.ts");
        assert!(matches!(outcome, Outcome::Unchecked(_)));
        assert!(digest.is_none());
    }
}
