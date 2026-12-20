use std::cmp::Reverse;
use std::fs;

use rayon::prelude::*;
use rustc_hash::FxHashMap;

use crate::files::paths::{FileStat, current_dir, with_discovered_file_stats};
const LPT_MINIMUM: usize = 16;
const PARALLEL_LPT_MINIMUM: usize = 256;

fn cached_size(
    path: &str,
    prefix: &str,
    cached: Option<&FxHashMap<String, FileStat>>,
    scratch: &mut String,
) -> Option<u64> {
    let stats = cached.filter(|stats| !stats.is_empty())?;
    if let Some(stat) = stats.get(path) {
        return Some(stat.size);
    }
    if path.starts_with('/') || prefix.is_empty() {
        return None;
    }
    scratch.clear();
    scratch.push_str(prefix);
    scratch.push_str(path);
    stats.get(scratch.as_str()).map(|stat| stat.size)
}

fn file_size(path: &str, prefix: &str, cached: Option<&FxHashMap<String, FileStat>>, scratch: &mut String) -> u64 {
    if let Some(size) = cached_size(path, prefix, cached, scratch) {
        return size;
    }
    fs::metadata(path).map(|metadata| metadata.len()).unwrap_or(0)
}

fn sequential_sizes(
    owned: Vec<String>,
    prefix: &str,
    cached: Option<&FxHashMap<String, FileStat>>,
) -> Vec<(u64, String)> {
    let mut scratch = String::new();
    owned
        .into_iter()
        .map(|path| {
            let size = file_size(&path, prefix, cached, &mut scratch);
            (size, path)
        })
        .collect()
}

fn parallel_sizes(
    owned: Vec<String>,
    prefix: &str,
    cached: Option<&FxHashMap<String, FileStat>>,
) -> Vec<(u64, String)> {
    owned
        .into_par_iter()
        .map_init(String::new, |scratch, path| {
            let size = file_size(&path, prefix, cached, scratch);
            (size, path)
        })
        .collect()
}

pub(super) fn sort_lpt(paths: &mut Vec<String>) {
    if paths.len() < LPT_MINIMUM {
        return;
    }
    let owned = std::mem::take(paths);
    let mut sized = with_discovered_file_stats(|cached| {
        let prefix = cached
            .filter(|stats| !stats.is_empty())
            .map(|_| format!("{}/", current_dir().trim_end_matches('/')))
            .unwrap_or_default();
        if owned.len() >= PARALLEL_LPT_MINIMUM {
            parallel_sizes(owned, &prefix, cached)
        } else {
            sequential_sizes(owned, &prefix, cached)
        }
    });
    sized.sort_unstable_by_key(|(size, _)| Reverse(*size));
    *paths = sized.into_iter().map(|(_, path)| path).collect();
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sort_lpt_uses_cached_absolute_stats_for_relative_paths() {
        use crate::files::paths::{S_IFREG, fresh_file_stats, join_path, record_discovered_file_stat};

        let _guard = fresh_file_stats();
        let cwd = current_dir();
        let mut paths = Vec::with_capacity(LPT_MINIMUM);
        for index in 0..LPT_MINIMUM {
            let relative = format!("virtual/missing_{index}.rs");
            let absolute = join_path(&cwd, &relative);
            record_discovered_file_stat(
                &absolute,
                FileStat {
                    mode: S_IFREG,
                    dev: 0,
                    ino: index as u64,
                    size: (index as u64 + 1) * 100,
                    mtime_ns: 0,
                    ctime_ns: 0,
                },
            );
            paths.push(relative);
        }
        sort_lpt(&mut paths);
        let expected: Vec<String> = (0..LPT_MINIMUM)
            .rev()
            .map(|index| format!("virtual/missing_{index}.rs"))
            .collect();
        assert_eq!(paths, expected);
    }
}
