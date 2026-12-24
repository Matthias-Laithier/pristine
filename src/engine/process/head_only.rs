use std::path::Path;
use std::thread;

use crate::files::classification::skip_reason;
use crate::syntax::Language;

use super::super::inspect::inspect_file_impl;
use super::super::plan::{FactNeeds, FilePlan};
use super::worker::Fresh;

const HEAD_ONLY_PAR_THRESHOLD: usize = 32;

pub(super) fn is_head_only_path(path: &str) -> bool {
    let target = Path::new(path);
    let non_parseable = Language::from_path(target).is_none() || skip_reason(target, b"").is_some();
    non_parseable && std::fs::symlink_metadata(target).is_ok_and(|meta| meta.file_type().is_file())
}

fn run_head_chunk(chunk: &[&String]) -> Vec<Fresh> {
    chunk
        .iter()
        .map(|path| {
            let (outcome, digest) = inspect_file_impl(path, &mut FilePlan::default(), FactNeeds::all());
            ((*path).clone(), outcome, digest)
        })
        .collect()
}

fn join_head_results(parts: Vec<thread::Result<Vec<Fresh>>>) -> Vec<Fresh> {
    parts
        .into_iter()
        .flat_map(|res| res.unwrap_or_else(|err| std::panic::resume_unwind(err)))
        .collect()
}

fn spawn_chunk<'scope, 'env>(
    scope: &'scope thread::Scope<'scope, 'env>,
    chunk: &'env [&'env String],
) -> thread::ScopedJoinHandle<'scope, Vec<Fresh>> {
    scope.spawn(move || run_head_chunk(chunk))
}

fn spawn_head_chunks(head_only: &[&String], chunk_size: usize) -> Vec<thread::Result<Vec<Fresh>>> {
    thread::scope(|scope| {
        let handles: Vec<_> = head_only
            .chunks(chunk_size)
            .map(|chunk| spawn_chunk(scope, chunk))
            .collect();
        handles.into_iter().map(thread::ScopedJoinHandle::join).collect()
    })
}

pub(super) fn inspect_head_only(head_only: &[&String], jobs: usize) -> Vec<Fresh> {
    if jobs <= 1 || head_only.len() < HEAD_ONLY_PAR_THRESHOLD {
        return run_head_chunk(head_only);
    }
    let worker_count = jobs.min(head_only.len() / HEAD_ONLY_PAR_THRESHOLD).max(1);
    let chunk_size = head_only.len().div_ceil(worker_count);
    join_head_results(spawn_head_chunks(head_only, chunk_size))
}
