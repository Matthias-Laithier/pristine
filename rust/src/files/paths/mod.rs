use std::cell::RefCell;

use rustc_hash::FxHashMap;

mod ops;
mod resolve;
mod stat;

pub use ops::{
    abspath, basename, current_dir, dirname, exists, is_ancestor, is_dir, is_file, is_symlink, join_path, normpath,
    pure_path_string, pure_posix_parts, python_name, python_suffix, rpartition, rsplit_once,
};
pub use resolve::{PathResolver, realpath};
pub(crate) use stat::with_discovered_file_stats;
pub use stat::{
    FileStat, S_IFDIR, S_IFLNK, S_IFMT, S_IFREG, discovered_file_stat, discovered_file_stats, lstat,
    record_discovered_file_stat, stat,
};

thread_local! {
    static RESOLVER: RefCell<Option<(String, PathResolver)>> = const { RefCell::new(None) };
}

pub struct FreshFileStatsGuard {
    previous_stats: Option<FxHashMap<String, FileStat>>,
    previous_resolver: Option<(String, PathResolver)>,
}

impl Drop for FreshFileStatsGuard {
    fn drop(&mut self) {
        stat::restore_fresh_stats(self.previous_stats.take());
        RESOLVER.with(|cell| *cell.borrow_mut() = self.previous_resolver.take());
    }
}

pub fn fresh_file_stats() -> FreshFileStatsGuard {
    let previous_stats = stat::replace_fresh_stats();
    let cwd = current_dir();
    let previous_resolver =
        RESOLVER.with(|cell| cell.borrow_mut().replace((cwd.clone(), PathResolver::canonical(&cwd))));
    FreshFileStatsGuard {
        previous_stats,
        previous_resolver,
    }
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
