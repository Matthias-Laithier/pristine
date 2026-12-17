//! Repository snapshots used to validate cached path findings.
//!
//! Port of `pristine/files/snapshot.py`. The snapshot key is derived from the
//! repository roots, the file stamps of every listed file, the selected check
//! ids, and the requested files. Python hashes a `marshal` encoding; the Rust
//! port hashes an equivalent deterministic binary encoding (the key is an
//! internal cache token, never user-visible).

use std::io;
use std::path::Path;
use std::sync::LazyLock;
use std::time::{SystemTime, UNIX_EPOCH};

use rustc_hash::{FxHashMap, FxHashSet};
use sha2::{Digest, Sha256};

use crate::files::git::{GIT_ENTRY, UNIGNORED_FILES, ls_files};
use crate::files::paths::{
    FileStat, PathResolver, discovered_file_stat, discovery_resolver, join_path, lstat, realpath, rpartition, stat,
};

pub const CONFIG_NAMES: [&str; 5] = [
    ".pristine.toml",
    "pristine.toml",
    "pyproject.toml",
    "package.json",
    "tsconfig.json",
];

/// One value of a path stamp, mirroring the mixed tuple Python returns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StampValue {
    Int(i128),
    Text(String),
}

/// Mixed integer/text stamp for a path (`snapshot.Stamp`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stamp(pub Vec<StampValue>);

impl Stamp {
    pub fn missing() -> Self {
        Self(vec![StampValue::Text("missing".to_string())])
    }

    pub fn is_missing(&self) -> bool {
        self.0.len() == 1 && matches!(&self.0[0], StampValue::Text(text) if text == "missing")
    }

    /// Compact JSON array, matching `json.dumps(stamp, separators=(",", ":"))`.
    pub fn to_json(&self) -> String {
        let mut encoded = String::new();
        encoded.push('[');
        for (index, value) in self.0.iter().enumerate() {
            if index > 0 {
                encoded.push(',');
            }
            match value {
                StampValue::Int(number) => encoded.push_str(&number.to_string()),
                StampValue::Text(text) => json_string(&mut encoded, text),
            }
        }
        encoded.push(']');
        encoded
    }
}

/// `snapshot.MISSING`.
pub static MISSING: LazyLock<Stamp> = LazyLock::new(Stamp::missing);
pub const MISSING_STAMP_JSON: &str = r#"["missing"]"#;

/// Writes a JSON string with `ensure_ascii=True` semantics.
pub(crate) fn json_string(encoded: &mut String, value: &str) {
    use std::fmt::Write;

    encoded.push('"');
    for character in value.chars() {
        match character {
            '"' => encoded.push_str("\\\""),
            '\\' => encoded.push_str("\\\\"),
            '\n' => encoded.push_str("\\n"),
            '\r' => encoded.push_str("\\r"),
            '\t' => encoded.push_str("\\t"),
            '\u{8}' => encoded.push_str("\\b"),
            '\u{c}' => encoded.push_str("\\f"),
            character if (character as u32) < 0x20 => {
                let _ = write!(encoded, "\\u{:04x}", character as u32);
            }
            character if (character as u32) <= 0x7f => encoded.push(character),
            character => {
                let codepoint = character as u32;
                if codepoint <= 0xffff {
                    let _ = write!(encoded, "\\u{codepoint:04x}");
                } else {
                    let offset = codepoint - 0x1_0000;
                    let high = 0xd800 + (offset >> 10);
                    let low = 0xdc00 + (offset & 0x3ff);
                    let _ = write!(encoded, "\\u{high:04x}\\u{low:04x}");
                }
            }
        }
    }
    encoded.push('"');
}

fn absent_error(error: &io::Error) -> bool {
    matches!(error.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory)
}

fn metadata_stamp(metadata: &FileStat) -> Vec<StampValue> {
    if metadata.is_dir() {
        return vec![
            StampValue::Int(i128::from(metadata.mode)),
            StampValue::Int(i128::from(metadata.dev)),
            StampValue::Int(i128::from(metadata.ino)),
        ];
    }
    vec![
        StampValue::Int(i128::from(metadata.mode)),
        StampValue::Int(i128::from(metadata.dev)),
        StampValue::Int(i128::from(metadata.ino)),
        StampValue::Int(i128::from(metadata.size)),
        StampValue::Int(metadata.mtime_ns),
        StampValue::Int(metadata.ctime_ns),
    ]
}

/// `snapshot.path_stamp`: `(stamp, latest change in nanoseconds)`.
pub fn path_stamp(path: &str, metadata: Option<&FileStat>) -> io::Result<(Stamp, i128)> {
    let meta = match metadata {
        Some(meta) => *meta,
        None => match lstat(path) {
            Ok(meta) => meta,
            Err(error) if absent_error(&error) => return Ok((MISSING.clone(), 0)),
            Err(error) => return Err(error),
        },
    };
    let stamp = metadata_stamp(&meta);
    let mut latest = if meta.is_dir() {
        0
    } else {
        meta.mtime_ns.max(meta.ctime_ns)
    };
    if !meta.is_symlink() {
        return Ok((Stamp(stamp), latest));
    }
    let target = stat(path)?;
    let mut values = stamp;
    values.push(StampValue::Text(realpath(path)));
    values.extend(metadata_stamp(&target));
    latest = latest.max(target.mtime_ns).max(target.ctime_ns);
    Ok((Stamp(values), latest))
}

fn ancestor_dirs(path: &str) -> Vec<String> {
    let mut directories = Vec::new();
    let mut current = Path::new(path).parent().map(Path::to_path_buf);
    while let Some(directory) = current {
        let text = if directory.as_os_str().is_empty() {
            ".".to_string()
        } else {
            directory.to_string_lossy().into_owned()
        };
        directories.push(text);
        let next = directory.parent().map(Path::to_path_buf);
        if next.as_deref() == Some(directory.as_path()) {
            break;
        }
        current = next;
    }
    directories
}

fn git_root(directory: &str, roots: &mut FxHashMap<String, Option<String>>) -> Option<String> {
    let mut pending: Vec<String> = Vec::new();
    let mut current = directory.to_string();
    while !roots.contains_key(&current) {
        pending.push(current.clone());
        let (parent, _, _) = rpartition(&current, '/');
        let parent = if parent.is_empty() {
            "/".to_string()
        } else {
            parent.to_string()
        };
        if Path::new(&current).join(GIT_ENTRY).exists() {
            roots.insert(current.clone(), Some(current.clone()));
        } else if parent == current {
            roots.insert(current.clone(), None);
        } else {
            current = parent;
        }
    }
    let root = roots.get(&current).cloned().flatten();
    for path in pending {
        roots.insert(path, root.clone());
    }
    root
}

fn roots(cwd: &str, files: &[String], resolver: &PathResolver) -> Option<FxHashSet<String>> {
    let mut cache: FxHashMap<String, Option<String>> = FxHashMap::default();
    let mut directories: FxHashSet<String> = FxHashSet::default();
    for file in files {
        let (directory, _, _) = rpartition(file, '/');
        directories.insert(if directory.is_empty() {
            "/".to_string()
        } else {
            directory.to_string()
        });
    }
    let mut found: FxHashSet<String> = FxHashSet::default();
    for directory in directories {
        let resolved = resolver.resolve_dir(&directory);
        let root = git_root(&resolved, &mut cache)?;
        found.insert(root);
    }
    if let Some(current) = git_root(cwd, &mut cache) {
        found.insert(current);
    }
    Some(found)
}

fn snapshot_paths(roots: &FxHashSet<String>, cwd: &str) -> Option<FxHashSet<String>> {
    let mut paths: FxHashSet<String> = FxHashSet::default();
    let mut config_dirs: FxHashSet<String> = FxHashSet::default();
    config_dirs.insert(cwd.to_string());
    config_dirs.extend(ancestor_dirs(cwd));
    for root in roots {
        let names = ls_files(Path::new(root), &UNIGNORED_FILES)?;
        let prefix = format!("{}/", root.trim_end_matches('/'));
        for name in names {
            paths.insert(format!("{}{}", prefix, name.trim_end_matches('/')));
        }
        config_dirs.insert(root.clone());
        config_dirs.extend(ancestor_dirs(root));
    }
    for directory in &config_dirs {
        for name in CONFIG_NAMES {
            paths.insert(join_path(directory, name));
        }
    }
    Some(paths)
}

/// Repository snapshot returned to the outcome cache.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoSnapshot {
    pub key: String,
    pub latest_ns: i128,
    pub paths: FxHashSet<String>,
    pub repository_key: String,
    pub started_ns: i128,
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;

    let mut encoded = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(encoded, "{byte:02x}");
    }
    encoded
}

fn now_ns() -> i128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos() as i128)
}

fn update_text(hasher: &mut Sha256, value: &str) {
    hasher.update((value.len() as u64).to_be_bytes());
    hasher.update(value.as_bytes());
}

fn update_stamp(hasher: &mut Sha256, stamp: &Stamp) {
    hasher.update((stamp.0.len() as u64).to_be_bytes());
    for value in &stamp.0 {
        match value {
            StampValue::Int(number) => {
                hasher.update([0u8]);
                hasher.update(number.to_be_bytes());
            }
            StampValue::Text(text) => {
                hasher.update([1u8]);
                update_text(hasher, text);
            }
        }
    }
}

fn update_path_stamp(hasher: &mut Sha256, path: &str, stamp: &Stamp) {
    update_text(hasher, path);
    update_stamp(hasher, stamp);
}

fn hash_rows(hasher: &mut Sha256, paths: &FxHashSet<String>, fresh: bool) -> Option<i128> {
    let mut latest = 0i128;
    let mut sorted: Vec<&String> = paths.iter().collect();
    sorted.sort();
    for path in sorted {
        let known = if fresh { None } else { discovered_file_stat(path) };
        let meta = match known {
            Some(meta) => Some(meta),
            None => match lstat(path) {
                Ok(meta) => Some(meta),
                Err(error) if absent_error(&error) => None,
                Err(_) => return None,
            },
        };
        let Some(meta) = meta else {
            hasher.update(b"X");
            update_path_stamp(hasher, path, &MISSING);
            continue;
        };
        if !meta.is_file() {
            let (stamp, changed) = path_stamp(path, Some(&meta)).ok()?;
            hasher.update(b"X");
            update_path_stamp(hasher, path, &stamp);
            latest = latest.max(changed);
            continue;
        }
        let modified = meta.mtime_ns;
        let changed = meta.ctime_ns;
        hasher.update(b"F");
        hasher.update(path.as_bytes());
        hasher.update(b"\0");
        hasher.update(meta.mode.to_be_bytes());
        hasher.update(meta.dev.to_be_bytes());
        hasher.update(meta.ino.to_be_bytes());
        hasher.update((meta.size as i64).to_be_bytes());
        hasher.update((modified as i64).to_be_bytes());
        hasher.update((changed as i64).to_be_bytes());
        latest = latest.max(modified.max(changed));
    }
    Some(latest)
}

fn update_texts(hasher: &mut Sha256, values: &[String]) {
    hasher.update((values.len() as u64).to_be_bytes());
    for value in values {
        update_text(hasher, value);
    }
}

/// `snapshot.repo_snapshot`.
pub fn repo_snapshot(cwd: &str, files: &[String], check_ids: &[String], fresh: bool) -> Option<RepoSnapshot> {
    let started_ns = now_ns();
    let prefix = format!("{}/", cwd.trim_end_matches('/'));
    let absolute: Vec<String> = files
        .iter()
        .map(|file| {
            if file.starts_with('/') {
                file.clone()
            } else {
                format!("{prefix}{file}")
            }
        })
        .collect();
    let resolver = if fresh {
        PathResolver::with_cache_ancestors()
    } else {
        discovery_resolver(cwd)
    };
    let roots = roots(cwd, &absolute, &resolver)?;
    if roots.is_empty() {
        return None;
    }
    let paths = snapshot_paths(&roots, cwd)?;
    let extra: FxHashSet<String> = absolute.iter().filter(|path| !paths.contains(*path)).cloned().collect();

    let mut hasher = Sha256::new();
    update_text(&mut hasher, cwd);
    let mut sorted_roots: Vec<&String> = roots.iter().collect();
    sorted_roots.sort();
    hasher.update((sorted_roots.len() as u64).to_be_bytes());
    for root in &sorted_roots {
        update_text(&mut hasher, root);
    }
    let latest = hash_rows(&mut hasher, &paths, fresh)?;
    let repository_key = hex(&hasher.clone().finalize());
    update_texts(&mut hasher, check_ids);
    update_texts(&mut hasher, files);
    let extra_latest = hash_rows(&mut hasher, &extra, fresh)?;
    let key = hex(&hasher.finalize());
    Some(RepoSnapshot {
        key,
        latest_ns: latest.max(extra_latest),
        paths: paths.union(&extra).cloned().collect(),
        repository_key,
        started_ns,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::test_support::{TempDir, commit_all, git_available, init_repo};

    #[test]
    fn missing_stamp_has_the_python_shape() {
        assert!(MISSING.is_missing());
        assert_eq!(MISSING.to_json(), MISSING_STAMP_JSON);
        let temp = TempDir::new("missing-stamp");
        let (stamp, latest) = path_stamp(&temp.path().join("nope.py").to_string_lossy(), None).unwrap();
        assert_eq!(stamp, *MISSING);
        assert_eq!(latest, 0);
    }

    #[test]
    fn stamps_describe_files_directories_and_symlinks() {
        let temp = TempDir::new("stamps");
        temp.write("file.py", "value = 1\n");
        let file = temp.path().join("file.py");
        let (stamp, latest) = path_stamp(&file.to_string_lossy(), None).unwrap();
        assert_eq!(stamp.0.len(), 6);
        assert!(matches!(stamp.0[0], StampValue::Int(_)));
        assert!(latest > 0);

        let (directory, directory_latest) = path_stamp(&temp.path().to_string_lossy(), None).unwrap();
        assert_eq!(directory.0.len(), 3);
        assert_eq!(directory_latest, 0);

        temp.symlink("link.py", &file);
        let (link, _) = path_stamp(&temp.path().join("link.py").to_string_lossy(), None).unwrap();
        assert_eq!(link.0.len(), 13);
        assert!(matches!(&link.0[6], StampValue::Text(text) if text.ends_with("file.py")));
    }

    #[test]
    fn json_stamps_escape_non_ascii_and_quotes() {
        let stamp = Stamp(vec![StampValue::Int(7), StampValue::Text("a\"b\\c/é".to_string())]);
        assert_eq!(stamp.to_json(), r#"[7,"a\"b\\c/\u00e9"]"#);
    }

    #[test]
    fn snapshots_cover_repository_files_and_config_paths() {
        if !git_available() {
            return;
        }
        let temp = TempDir::new("snapshot");
        init_repo(temp.path());
        temp.write("app.py", "value = 1\n");
        commit_all(temp.path(), "init");
        temp.write("untracked.py", "value = 2\n");

        let cwd = temp.path().to_string_lossy().into_owned();
        let files = vec!["app.py".to_string()];
        let check_ids = vec!["STR-9".to_string()];
        let snapshot = repo_snapshot(&cwd, &files, &check_ids, false).expect("snapshot");
        assert!(snapshot.paths.contains(&format!("{cwd}/app.py")));
        assert!(snapshot.paths.contains(&format!("{cwd}/untracked.py")));
        assert!(snapshot.paths.contains(&format!("{cwd}/pyproject.toml")));
        assert!(snapshot.key.len() == 64);
        assert!(snapshot.repository_key.len() == 64);
        assert!(snapshot.started_ns > 0);

        std::thread::sleep(std::time::Duration::from_millis(5));
        temp.write("app.py", "value = 3\n");
        let updated = repo_snapshot(&cwd, &files, &check_ids, false).expect("snapshot");
        assert_ne!(snapshot.key, updated.key);
        assert_ne!(snapshot.repository_key, updated.repository_key);
    }

    #[test]
    fn snapshots_require_a_repository() {
        let temp = TempDir::new("snapshot-no-repo");
        temp.write("app.py", "value = 1\n");
        let cwd = temp.path().to_string_lossy().into_owned();
        assert!(repo_snapshot(&cwd, &["app.py".to_string()], &[], false).is_none());
    }
}
