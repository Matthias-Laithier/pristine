use std::path::Path;
use std::thread;

use rustc_hash::FxHashMap;

use crate::files::classification::skip_reason;
use crate::files::paths::{FileStat, current_dir, with_discovered_file_stats};
use crate::syntax::Language;

use super::super::inspect::inspect_file_impl;
use super::super::plan::{FactNeeds, FilePlan};
use super::worker::Fresh;

const HEAD_ONLY_PAR_THRESHOLD: usize = 32;

fn cached_is_file(
    path: &str,
    prefix: &str,
    cached: Option<&FxHashMap<String, FileStat>>,
    scratch: &mut String,
) -> Option<bool> {
    let stats = cached.filter(|stats| !stats.is_empty())?;
    if let Some(stat) = stats.get(path) {
        return Some(stat.is_file());
    }
    if path.starts_with('/') || prefix.is_empty() {
        return None;
    }
    scratch.clear();
    scratch.push_str(prefix);
    scratch.push_str(path);
    stats.get(scratch.as_str()).map(FileStat::is_file)
}

fn is_regular_file(
    path: &str,
    prefix: &str,
    cached: Option<&FxHashMap<String, FileStat>>,
    scratch: &mut String,
) -> bool {
    if let Some(is_file) = cached_is_file(path, prefix, cached, scratch) {
        return is_file;
    }
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_file())
}

pub(super) fn partition_head_only(paths: &[String]) -> (Vec<&String>, Vec<&String>) {
    with_discovered_file_stats(|cached| {
        let prefix = cached
            .filter(|stats| !stats.is_empty())
            .map(|_| format!("{}/", current_dir().trim_end_matches('/')))
            .unwrap_or_default();
        let mut scratch = String::new();
        paths.iter().partition(|path| {
            let target = Path::new(path.as_str());
            let non_parseable = Language::from_path(target).is_none() || skip_reason(target, b"").is_some();
            non_parseable && is_regular_file(path.as_str(), &prefix, cached, &mut scratch)
        })
    })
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
