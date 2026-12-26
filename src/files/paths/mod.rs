use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError, RwLock};

use rustc_hash::FxHashMap;

pub(crate) mod markers;
mod ops;
mod resolve;
mod stat;

pub(crate) use markers::SharedDirMarkers;
pub use ops::{
    abspath, basename, current_dir, dirname, exists, is_ancestor, is_dir, is_file, is_symlink, join_path, normpath,
    pure_path_string, pure_posix_parts, python_name, python_suffix, rpartition, rsplit_once,
};
pub use resolve::{PathResolver, realpath};
pub use stat::{FileStat, S_IFDIR, S_IFLNK, S_IFMT, S_IFREG, lstat, stat};

pub(crate) type SharedFileStats = Arc<RwLock<FxHashMap<String, FileStat>>>;

thread_local! {
    static FRESH_STATS: RefCell<Option<SharedFileStats>> = const { RefCell::new(None) };
    static FRESH_DIR_MARKERS: RefCell<Option<SharedDirMarkers>> = const { RefCell::new(None) };
    static RESOLVER: RefCell<Option<(String, PathResolver)>> = const { RefCell::new(None) };
}

pub struct FreshFileStatsGuard {
    previous_stats: Option<SharedFileStats>,
    previous_markers: Option<SharedDirMarkers>,
    previous_resolver: Option<(String, PathResolver)>,
}

impl Drop for FreshFileStatsGuard {
    fn drop(&mut self) {
        FRESH_STATS.with(|cell| *cell.borrow_mut() = self.previous_stats.take());
        FRESH_DIR_MARKERS.with(|cell| *cell.borrow_mut() = self.previous_markers.take());
        RESOLVER.with(|cell| *cell.borrow_mut() = self.previous_resolver.take());
    }
}

pub(crate) struct FreshStatsScopeGuard {
    previous: Option<SharedFileStats>,
}

impl Drop for FreshStatsScopeGuard {
    fn drop(&mut self) {
        FRESH_STATS.with(|cell| *cell.borrow_mut() = self.previous.take());
    }
}

pub fn fresh_file_stats() -> FreshFileStatsGuard {
    let fresh = Arc::new(RwLock::new(FxHashMap::default()));
    let markers = Arc::new(Mutex::new(FxHashMap::default()));
    let previous_stats = FRESH_STATS.with(|cell| cell.borrow_mut().replace(fresh));
    let previous_markers = FRESH_DIR_MARKERS.with(|cell| cell.borrow_mut().replace(markers));
    let cwd = current_dir();
    let previous_resolver =
        RESOLVER.with(|cell| cell.borrow_mut().replace((cwd.clone(), PathResolver::canonical(&cwd))));
    FreshFileStatsGuard {
        previous_stats,
        previous_markers,
        previous_resolver,
    }
}

pub(crate) fn current_fresh_stats() -> Option<SharedFileStats> {
    FRESH_STATS.with(|cell| cell.borrow().clone())
}

pub(crate) fn attach_fresh_stats(stats: Option<SharedFileStats>) -> FreshStatsScopeGuard {
    let previous = FRESH_STATS.with(|cell| std::mem::replace(&mut *cell.borrow_mut(), stats));
    FreshStatsScopeGuard { previous }
}

pub fn discovered_file_stat(path: &str) -> Option<FileStat> {
    FRESH_STATS.with(|cell| {
        let guard = cell.borrow();
        let stats = guard.as_ref()?.read().unwrap_or_else(PoisonError::into_inner);
        stats.get(path).copied()
    })
}

pub fn discovered_file_stats() -> Option<FxHashMap<String, FileStat>> {
    FRESH_STATS.with(|cell| {
        let guard = cell.borrow();
        let stats = guard.as_ref()?.read().unwrap_or_else(PoisonError::into_inner);
        Some(stats.clone())
    })
}

pub(crate) fn with_discovered_file_stats<R>(read: impl FnOnce(Option<&FxHashMap<String, FileStat>>) -> R) -> R {
    FRESH_STATS.with(|cell| {
        let guard = cell.borrow();
        match guard.as_ref() {
            Some(shared) => {
                let stats = shared.read().unwrap_or_else(PoisonError::into_inner);
                read(Some(&stats))
            }
            None => read(None),
        }
    })
}

pub fn record_discovered_file_stat(path: &str, stat: FileStat) {
    FRESH_STATS.with(|cell| {
        if let Some(shared) = cell.borrow().as_ref() {
            shared
                .write()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(path.to_string(), stat);
        }
    });
}

pub(crate) fn has_fresh_stats() -> bool {
    FRESH_STATS.with(|cell| cell.borrow().is_some())
}

pub(crate) fn record_discovered_file_stats(entries: impl IntoIterator<Item = (String, FileStat)>) {
    FRESH_STATS.with(|cell| {
        if let Some(shared) = cell.borrow().as_ref() {
            shared.write().unwrap_or_else(PoisonError::into_inner).extend(entries);
        }
    });
}

pub(crate) fn record_discovered_dir_markers(entries: impl IntoIterator<Item = (PathBuf, u32)>) {
    FRESH_DIR_MARKERS.with(|cell| {
        if let Some(shared) = cell.borrow().as_ref() {
            shared.lock().unwrap_or_else(PoisonError::into_inner).extend(entries);
        }
    });
}

pub(crate) fn fresh_dir_markers_snapshot() -> Option<SharedDirMarkers> {
    FRESH_DIR_MARKERS.with(|cell| cell.borrow().clone())
}

pub fn discovery_resolver(cwd: &str) -> PathResolver {
    RESOLVER.with(|cell| match cell.borrow().as_ref() {
        Some((captured, resolver)) if captured == cwd => resolver.clone(),
        _ => PathResolver::with_cache_ancestors(),
    })
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
