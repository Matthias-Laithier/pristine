//! Path probes used by the outcome cache to notice filesystem changes.
//!
//! Port of the portable parts of `pristine/files/path_probes.py`. The Python
//! version instruments `sys.monitoring` to observe filesystem calls made by
//! checks; that machinery is interpreter-specific. The stamps, layout entry
//! kinds, and JSON encoding it feeds are ported here unchanged.

use std::fs;
use std::io;
use std::path::Path;
use std::sync::LazyLock;

use rustc_hash::{FxHashMap, FxHashSet};

use crate::files::path_roles::{CACHE_DIRECTORIES, RESULT_CACHE_DIRECTORY};
use crate::files::paths::{FileStat, S_IFDIR, S_IFMT, S_IFREG};
use crate::files::snapshot::{Stamp, json_string, path_stamp};

pub static LAYOUT_EXCLUDED: LazyLock<FxHashSet<&'static str>> = LazyLock::new(|| {
    CACHE_DIRECTORIES
        .iter()
        .copied()
        .chain(std::iter::once(RESULT_CACHE_DIRECTORY))
        .collect()
});

pub const SOURCE_AREAS: [&str; 4] = [
    "/pristine/checks/",
    "/pristine/imports/",
    "/pristine/contract/",
    "/pristine/files/paths.py",
];

pub const CACHE_MODULES: [&str; 2] = ["/import_cache.py", "/extraction_cache.py"];

/// CPython monitoring tool ids reserved by the Python implementation.
pub const MONITOR_TOOL_IDS: [u32; 2] = [3, 4];

/// Observation key: a location plus whether it was a directory listing.
pub type Probe = (String, bool);

fn absent_error(error: &io::Error) -> bool {
    matches!(error.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory)
}

/// Kind bits for a directory entry, following symlinks for the link itself.
pub fn entry_kind(entry: &fs::DirEntry) -> io::Result<u32> {
    let file_type = entry.file_type()?;
    if !file_type.is_symlink() {
        return Ok(if file_type.is_dir() {
            S_IFDIR
        } else if file_type.is_file() {
            S_IFREG
        } else {
            0
        });
    }
    match fs::metadata(entry.path()) {
        Ok(metadata) => Ok(FileStat::from_metadata(&metadata).file_type_bits() & S_IFMT),
        Err(error) if absent_error(&error) => Ok(0),
        Err(error) => Err(error),
    }
}

fn layout_json(entries: &[(String, u32)]) -> String {
    let mut encoded = String::from("[");
    for (index, (name, kind)) in entries.iter().enumerate() {
        if index > 0 {
            encoded.push(',');
        }
        encoded.push('[');
        json_string(&mut encoded, name);
        encoded.push(',');
        encoded.push_str(&kind.to_string());
        encoded.push(']');
    }
    encoded.push(']');
    encoded
}

/// Sorted `(name, kind)` entries, excluding cache directories.
pub fn layout_entries(path: impl AsRef<Path>) -> io::Result<Vec<(String, u32)>> {
    let mut entries: Vec<(String, u32)> = Vec::new();
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if LAYOUT_EXCLUDED.contains(name.as_str()) {
            continue;
        }
        entries.push((name, entry_kind(&entry)?));
    }
    entries.sort();
    Ok(entries)
}

/// JSON stamp for a path; directory listings include the layout entries.
pub fn probe_stamp(path: &str, listing: bool) -> io::Result<(String, i128)> {
    let (stamp, latest) = path_stamp(path, None)?;
    let values = if listing && !stamp.is_missing() {
        layout_json(&layout_entries(path)?)
    } else {
        stamp.to_json()
    };
    Ok((values, latest))
}

/// Serializes a stamp the same way `probe_stamp` does, without touching disk.
pub fn stamp_json(stamp: &Stamp) -> String {
    stamp.to_json()
}

/// Bookkeeping for filesystem probes made while running path checks.
///
/// The Python implementation observes `os`/`Path` calls through
/// `sys.monitoring`. Rust callers record the equivalent probes explicitly with
/// [`PathProbes::note`]; the stability check and returned shape are identical.
#[derive(Debug, Clone, Default)]
pub struct PathProbes {
    known: FxHashSet<String>,
    observed: FxHashMap<Probe, (String, i128)>,
    failed: bool,
}

impl PathProbes {
    pub fn new(known: FxHashSet<String>) -> Self {
        Self {
            known,
            observed: FxHashMap::default(),
            failed: false,
        }
    }

    /// Records the stamp of a path, ignoring files already known to the caller
    /// unless a directory listing was probed.
    pub fn note(&mut self, path: &str, listing: bool) {
        if (self.known.contains(path) && !listing) || self.observed.contains_key(&(path.to_string(), listing)) {
            return;
        }
        match probe_stamp(path, listing) {
            Ok(stamp) => {
                self.observed.insert((path.to_string(), listing), stamp);
            }
            Err(_) => self.failed = true,
        }
    }

    /// Marks the probe set as failed, matching an exception from a check.
    pub fn fail(&mut self) {
        self.failed = true;
    }

    /// Returns sorted `(path, listing, stamp)` triples if every observation is
    /// still current, otherwise `None`.
    pub fn stamps(&self) -> Option<Vec<(String, bool, String)>> {
        if self.failed {
            return None;
        }
        let mut current: FxHashMap<Probe, (String, i128)> = FxHashMap::default();
        for key in self.observed.keys() {
            match probe_stamp(&key.0, key.1) {
                Ok(stamp) => {
                    current.insert(key.clone(), stamp);
                }
                Err(_) => return None,
            }
        }
        if current != self.observed {
            return None;
        }
        let mut stamps: Vec<(String, bool, String)> = current
            .into_iter()
            .map(|((path, listing), (stamp, _))| (path, listing, stamp))
            .collect();
        stamps.sort();
        Some(stamps)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::snapshot::MISSING_STAMP_JSON;
    use crate::files::test_support::TempDir;

    #[test]
    fn layout_entries_sort_names_and_skip_cache_directories() {
        let temp = TempDir::new("layout");
        temp.write("b.py", "value = 1\n");
        temp.write("a.py", "value = 1\n");
        temp.mkdir("__pycache__");
        temp.mkdir(".pristine_cache");
        let entries = layout_entries(temp.path()).expect("layout");
        assert_eq!(
            entries.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(),
            ["a.py", "b.py"]
        );
        assert!(entries.iter().all(|(_, kind)| *kind == S_IFREG));
    }

    #[cfg(unix)]
    #[test]
    fn entry_kinds_follow_links_and_report_missing_targets_as_zero() {
        let temp = TempDir::new("entry-kind");
        temp.write("file.py", "value = 1\n");
        temp.symlink("link.py", temp.path().join("file.py"));
        temp.symlink("broken.py", temp.path().join("missing.py"));

        let entries = layout_entries(temp.path()).expect("layout");
        let kind = |name: &str| {
            entries
                .iter()
                .find(|(entry, _)| entry == name)
                .map(|(_, kind)| *kind)
                .expect("entry")
        };
        assert_eq!(kind("file.py"), S_IFREG);
        assert_eq!(kind("link.py"), S_IFREG);
        assert_eq!(kind("broken.py"), 0);
    }

    #[test]
    fn probe_stamps_match_missing_and_listing_shapes() {
        let temp = TempDir::new("probe-stamp");
        let missing = temp.path().join("missing.py");
        let (stamp, latest) = probe_stamp(&missing.to_string_lossy(), false).unwrap();
        assert_eq!(stamp, MISSING_STAMP_JSON);
        assert_eq!(latest, 0);

        temp.write("file.py", "value = 1\n");
        let (stamp, latest) = probe_stamp(&temp.path().join("file.py").to_string_lossy(), false).unwrap();
        assert!(stamp.starts_with('['));
        assert_eq!(stamp.matches(',').count(), 5);
        assert!(latest > 0);

        let (listing, _) = probe_stamp(&temp.path().to_string_lossy(), true).unwrap();
        assert_eq!(listing, r#"[["file.py",32768]]"#);
    }

    #[test]
    fn stamp_json_does_not_touch_the_filesystem() {
        let stamp = Stamp::missing();
        assert_eq!(stamp_json(&stamp), MISSING_STAMP_JSON);
    }

    #[test]
    fn path_probes_report_stable_observations_only() {
        let temp = TempDir::new("probes");
        temp.write("file.py", "value = 1\n");
        let file = temp.path().join("file.py").to_string_lossy().into_owned();
        let directory = temp.path().to_string_lossy().into_owned();

        let mut probes = PathProbes::new(FxHashSet::from_iter([file.clone()]));
        probes.note(&file, false);
        assert!(probes.stamps().unwrap().is_empty());
        probes.note(&directory, true);
        let stamps = probes.stamps().expect("stable");
        assert_eq!(stamps.len(), 1);
        assert_eq!(stamps[0].0, directory);
        assert!(stamps[0].1);
        assert!(stamps[0].2.contains("file.py"));

        temp.write("other.py", "value = 2\n");
        assert!(probes.stamps().is_none());

        probes.fail();
        assert!(probes.stamps().is_none());
    }
}
