use std::fs;
use std::io;
use std::path::Path;

use rayon::prelude::*;
use rustc_hash::FxHashMap;

use super::ops::is_symlink;
use super::resolve::{PathResolver, realpath};
use super::{has_fresh_stats, record_discovered_file_stat, record_discovered_file_stats};

const PARALLEL_STAT_THRESHOLD: usize = 256;

pub const S_IFMT: u32 = 0o170_000;
pub const S_IFREG: u32 = 0o100_000;
pub const S_IFDIR: u32 = 0o040_000;
pub const S_IFLNK: u32 = 0o120_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileStat {
    pub mode: u32,
    pub dev: u64,
    pub ino: u64,
    pub size: u64,
    pub mtime_ns: i128,
    pub ctime_ns: i128,
}

impl FileStat {
    #[cfg(unix)]
    pub fn from_metadata(metadata: &fs::Metadata) -> Self {
        use std::os::unix::fs::MetadataExt;

        Self {
            mode: metadata.mode(),
            dev: metadata.dev(),
            ino: metadata.ino(),
            size: metadata.size(),
            mtime_ns: i128::from(metadata.mtime()) * 1_000_000_000 + i128::from(metadata.mtime_nsec()),
            ctime_ns: i128::from(metadata.ctime()) * 1_000_000_000 + i128::from(metadata.ctime_nsec()),
        }
    }

    #[cfg(not(unix))]
    pub fn from_metadata(metadata: &fs::Metadata) -> Self {
        use std::time::UNIX_EPOCH;

        let file_type = metadata.file_type();
        let mode = match file_type.is_symlink() {
            true => S_IFLNK,
            false if file_type.is_dir() => S_IFDIR,
            false => S_IFREG,
        };
        let nanos = |value: io::Result<std::time::SystemTime>| {
            value
                .ok()
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |duration| duration.as_nanos() as i128)
        };
        Self {
            mode,
            dev: 0,
            ino: 0,
            size: metadata.len(),
            mtime_ns: nanos(metadata.modified()),
            ctime_ns: nanos(metadata.created()),
        }
    }

    pub fn file_type_bits(&self) -> u32 {
        self.mode & S_IFMT
    }

    pub fn is_file(&self) -> bool {
        self.file_type_bits() == S_IFREG
    }

    pub fn is_dir(&self) -> bool {
        self.file_type_bits() == S_IFDIR
    }

    pub fn is_symlink(&self) -> bool {
        self.file_type_bits() == S_IFLNK
    }

    pub fn signature(&self) -> (u64, u64, u64, i128, i128) {
        (self.dev, self.ino, self.size, self.mtime_ns, self.ctime_ns)
    }
}

pub fn lstat(path: impl AsRef<Path>) -> io::Result<FileStat> {
    fs::symlink_metadata(path).map(|metadata| FileStat::from_metadata(&metadata))
}

pub fn stat(path: impl AsRef<Path>) -> io::Result<FileStat> {
    fs::metadata(path).map(|metadata| FileStat::from_metadata(&metadata))
}

fn store_regular(path: &str, stat: FileStat, stats: &mut FxHashMap<String, FileStat>) {
    if stat.is_file() {
        stats.insert(path.to_string(), stat);
    }
}

fn record_link(path: &str, stats: Option<&mut FxHashMap<String, FileStat>>) -> bool {
    let Some(stats) = stats else {
        return is_symlink(path);
    };
    let Some(stat) = lstat(path).ok() else {
        return false;
    };
    store_regular(path, stat, stats);
    stat.is_symlink()
}

fn recorded_link(path: &str) -> bool {
    let Some(stat) = lstat(path).ok() else {
        return false;
    };
    if stat.is_file() {
        record_discovered_file_stat(path, stat);
    }
    stat.is_symlink()
}

fn finish_resolution(candidate: String, symlink: bool) -> String {
    if symlink { realpath(&candidate) } else { candidate }
}

fn stat_candidate(candidate: String) -> (String, Option<FileStat>) {
    let Ok(stat) = lstat(&candidate) else {
        return (candidate, None);
    };
    if stat.is_symlink() {
        return (realpath(&candidate), None);
    }
    (candidate, stat.is_file().then_some(stat))
}

impl PathResolver {
    pub fn resolve(
        &self,
        location: &str,
        symlink: Option<bool>,
        stats: Option<&mut FxHashMap<String, FileStat>>,
    ) -> String {
        let candidate = self.candidate(location);
        let symlink = symlink.unwrap_or_else(|| record_link(&candidate, stats));
        finish_resolution(candidate, symlink)
    }

    pub fn resolve_recorded(&self, location: &str) -> String {
        let candidate = self.candidate(location);
        let symlink = recorded_link(&candidate);
        finish_resolution(candidate, symlink)
    }

    pub fn resolve_recorded_batch(&self, candidates: Vec<String>) -> Vec<String> {
        let entries: Vec<(String, Option<FileStat>)> = if candidates.len() >= PARALLEL_STAT_THRESHOLD {
            candidates.into_par_iter().map(stat_candidate).collect()
        } else {
            candidates.into_iter().map(stat_candidate).collect()
        };
        if !has_fresh_stats() {
            return entries.into_iter().map(|(path, _)| path).collect();
        }
        let mut paths = Vec::with_capacity(entries.len());
        let mut recorded = Vec::with_capacity(entries.len());
        for (path, stat) in entries {
            if let Some(stat) = stat {
                recorded.push((path.clone(), stat));
            }
            paths.push(path);
        }
        record_discovered_file_stats(recorded);
        paths
    }
}
