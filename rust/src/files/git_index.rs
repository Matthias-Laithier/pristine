//! Repository layout detection, configuration, and `.git/index` decoding.
//!
//! `git ls-files` costs tens of milliseconds per call because a new process has
//! to start, so discovery reads the index itself. This module resolves the git
//! directory the way git does (a `.git` directory, a `.git` file for linked
//! worktrees and submodules, and a `commondir` file for the shared directory),
//! reads the configuration values that change listing, and decodes index
//! formats 2 to 4. Every input it cannot model exactly is reported as `None` so
//! callers can fall back to the binary.

use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use rustc_hash::FxHashMap;

use crate::files::git::GIT_ENTRY;

const GIT_DIRECTORY_ENTRY: &str = "gitdir:";
const COMMON_DIRECTORY_FILE: &str = "commondir";
const HEAD_FILE: &str = "HEAD";
const OBJECTS_DIRECTORY: &str = "objects";
const REFS_DIRECTORY: &str = "refs";
const REFS_PREFIX: &str = "refs/";
const SYMBOLIC_REFERENCE_PREFIX: &str = "ref: ";
const SHA1_HEX_LENGTH: usize = 40;
const SHA256_HEX_LENGTH: usize = 64;
pub const INDEX_FILE: &str = "index";
const INFO_DIRECTORY: &str = "info";
const EXCLUDE_FILE: &str = "exclude";
const CONFIG_FILE: &str = "config";
const HOME_CONFIG_FILE: &str = ".gitconfig";
const XDG_CONFIG_FILE: &str = "git/config";
pub const XDG_IGNORE_FILE: &str = "git/ignore";
const SYSTEM_CONFIG_FILE: &str = "/etc/gitconfig";

const INDEX_SIGNATURE: [u8; 4] = *b"DIRC";
const INDEX_HEADER_BYTES: usize = 12;
const INDEX_ENTRY_BYTES: usize = 62;
const INDEX_EXTENDED_FLAG: u16 = 0x4000;
const INDEX_ALIGNMENT: usize = 8;
const INDEX_EXTENSION_HEADER_BYTES: usize = 8;
const INDEX_TRAILER_BYTES: usize = 20;
const MIN_INDEX_VERSION: u32 = 2;
const MAX_INDEX_VERSION: u32 = 4;

/// `$HOME`, matching what git uses to locate global configuration.
pub fn home_directory() -> Option<PathBuf> {
    env::var_os("HOME").filter(|home| !home.is_empty()).map(PathBuf::from)
}

/// `$XDG_CONFIG_HOME`, defaulting to `$HOME/.config`.
pub fn xdg_config_home() -> Option<PathBuf> {
    match env::var_os("XDG_CONFIG_HOME").filter(|value| !value.is_empty()) {
        Some(value) => Some(PathBuf::from(value)),
        None => home_directory().map(|home| home.join(".config")),
    }
}

/// Expands a leading `~` the way git expands user paths.
pub fn expand_home(value: &str) -> PathBuf {
    match value.strip_prefix("~/") {
        Some(rest) => match home_directory() {
            Some(home) => home.join(rest),
            None => PathBuf::from(value),
        },
        None => PathBuf::from(value),
    }
}

/// Configuration as git would resolve it: later files and keys win.
#[derive(Debug, Default)]
pub struct Configuration {
    values: FxHashMap<String, String>,
}

impl Configuration {
    /// Reads the system, global, and repository configuration files.
    pub fn load(git_dir: &Path) -> Self {
        let mut values = FxHashMap::default();
        for path in config_paths(git_dir) {
            let Ok(contents) = fs::read_to_string(&path) else {
                continue;
            };
            parse_config(&contents, &mut values);
        }
        Self { values }
    }

    pub fn value(&self, section: &str, key: &str) -> Option<&str> {
        self.values.get(&format!("{section}.{key}")).map(String::as_str)
    }

    /// Whether `core.bare` is enabled, which makes listing fail.
    pub fn is_bare(&self) -> bool {
        self.value("core", "bare").is_some_and(is_enabled)
    }

    /// Whether the repository uses an index layout other than SHA-1.
    pub fn has_foreign_object_format(&self) -> bool {
        self.value("extensions", "objectformat")
            .is_some_and(|format| !format.eq_ignore_ascii_case("sha1"))
    }
}

fn is_enabled(value: &str) -> bool {
    matches!(value.to_ascii_lowercase().as_str(), "true" | "yes" | "on" | "1")
}

fn config_paths(git_dir: &Path) -> Vec<PathBuf> {
    let mut paths = vec![PathBuf::from(SYSTEM_CONFIG_FILE)];
    if let Some(xdg) = xdg_config_home() {
        paths.push(xdg.join(XDG_CONFIG_FILE));
    }
    if let Some(home) = home_directory() {
        paths.push(home.join(HOME_CONFIG_FILE));
    }
    paths.push(git_dir.join(CONFIG_FILE));
    paths
}

fn parse_config(contents: &str, values: &mut FxHashMap<String, String>) {
    let mut section = String::new();
    for line in contents.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if let Some(rest) = line.strip_prefix('[') {
            let name = rest.split(']').next().unwrap_or_default();
            section = name
                .split(|character: char| character.is_whitespace() || character == '"')
                .next()
                .unwrap_or_default()
                .to_ascii_lowercase();
            continue;
        }
        let Some((name, value)) = line.split_once('=') else {
            continue;
        };
        values.insert(
            format!("{section}.{}", name.trim().to_ascii_lowercase()),
            unquote(value.trim()).to_string(),
        );
    }
}

fn unquote(value: &str) -> &str {
    match value.strip_prefix('"').and_then(|rest| rest.strip_suffix('"')) {
        Some(unquoted) => unquoted,
        None => value,
    }
}

/// A working tree and the git directories that describe it.
#[derive(Debug, Clone)]
pub struct Repository {
    worktree: PathBuf,
    git_dir: PathBuf,
    common_dir: PathBuf,
}

impl Repository {
    /// Climbs from `directory` to the closest `.git` entry, like git setup.
    ///
    /// Returns `None` when the entry is not a usable git directory, which git
    /// also reports as "not a repository" rather than skipping it.
    pub fn discover(directory: &Path) -> Option<Self> {
        let anchor = match fs::metadata(directory) {
            Ok(metadata) if metadata.is_dir() => directory,
            Ok(_) => directory.parent()?,
            Err(_) => return None,
        };
        let mut current: Option<&Path> = Some(anchor);
        while let Some(folder) = current {
            let entry = folder.join(GIT_ENTRY);
            if entry.exists() {
                let git_dir = resolve_git_directory(&entry)?;
                let common_dir = resolve_common_directory(&git_dir);
                return Some(Self {
                    worktree: folder.to_path_buf(),
                    git_dir,
                    common_dir,
                });
            }
            current = folder.parent();
        }
        None
    }

    pub fn worktree(&self) -> &Path {
        &self.worktree
    }

    pub fn git_dir(&self) -> &Path {
        &self.git_dir
    }

    /// `$GIT_DIR/info/exclude`, shared through `commondir` for worktrees.
    pub fn info_exclude_path(&self) -> PathBuf {
        self.common_dir.join(INFO_DIRECTORY).join(EXCLUDE_FILE)
    }

    /// Index paths in index order; empty when the repository has no index.
    pub fn index_paths(&self) -> Option<Vec<String>> {
        let bytes = match fs::read(self.git_dir.join(INDEX_FILE)) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Some(Vec::new()),
            Err(_) => return None,
        };
        parse_index(&bytes)
    }
}

fn resolve_git_directory(entry: &Path) -> Option<PathBuf> {
    let git_dir = read_git_directory(entry)?;
    let common = resolve_common_directory(&git_dir);
    let usable =
        has_valid_head(&git_dir) && common.join(OBJECTS_DIRECTORY).is_dir() && common.join(REFS_DIRECTORY).is_dir();
    usable.then_some(git_dir)
}

/// The git directory named by a `.git` entry, without validating it.
///
/// A `.git` file is used by linked worktrees and submodules and holds a
/// `gitdir:` line that may be relative to the entry's directory.
fn read_git_directory(entry: &Path) -> Option<PathBuf> {
    if entry.is_dir() {
        return Some(entry.to_path_buf());
    }
    let contents = fs::read_to_string(entry).ok()?;
    let target = contents.trim().strip_prefix(GIT_DIRECTORY_ENTRY)?.trim();
    if target.is_empty() {
        return None;
    }
    let path = expand_home(target);
    Some(if path.is_absolute() {
        path
    } else {
        entry.parent()?.join(path)
    })
}

fn resolve_common_directory(git_dir: &Path) -> PathBuf {
    let Ok(contents) = fs::read_to_string(git_dir.join(COMMON_DIRECTORY_FILE)) else {
        return git_dir.to_path_buf();
    };
    let target = contents.trim();
    if target.is_empty() {
        return git_dir.to_path_buf();
    }
    let path = PathBuf::from(target);
    let joined = if path.is_absolute() { path } else { git_dir.join(path) };
    if joined.is_dir() { joined } else { git_dir.to_path_buf() }
}

/// Whether `directory` holds a usable nested repository, such as a submodule.
pub fn is_nested_repository(directory: &Path) -> bool {
    let entry = directory.join(GIT_ENTRY);
    entry.exists() && resolve_git_directory(&entry).is_some()
}

/// Git's `validate_headref`: a symbolic reference or a detached object id.
fn has_valid_head(git_dir: &Path) -> bool {
    let Ok(contents) = fs::read_to_string(git_dir.join(HEAD_FILE)) else {
        return false;
    };
    let head = contents.trim_end();
    match head.strip_prefix(SYMBOLIC_REFERENCE_PREFIX) {
        Some(reference) => reference.starts_with(REFS_PREFIX) || reference == HEAD_FILE,
        None => {
            matches!(head.len(), SHA1_HEX_LENGTH | SHA256_HEX_LENGTH)
                && head.bytes().all(|byte| byte.is_ascii_hexdigit())
        }
    }
}

/// Decodes index formats 2 to 4 into their path list, in stored order.
///
/// Returns `None` for formats and extensions that cannot be reproduced
/// exactly, including split and sparse indexes.
pub fn parse_index(bytes: &[u8]) -> Option<Vec<String>> {
    if bytes.len() < INDEX_HEADER_BYTES || bytes[..INDEX_SIGNATURE.len()] != INDEX_SIGNATURE {
        return None;
    }
    let version = u32::from_be_bytes(bytes.get(4..8)?.try_into().ok()?);
    if !(MIN_INDEX_VERSION..=MAX_INDEX_VERSION).contains(&version) {
        return None;
    }
    let count = u32::from_be_bytes(bytes.get(8..INDEX_HEADER_BYTES)?.try_into().ok()?) as usize;
    let mut paths: Vec<String> = Vec::with_capacity(count);
    let mut previous = String::new();
    let mut cursor = INDEX_HEADER_BYTES;
    for _ in 0..count {
        let start = cursor;
        let header = bytes.get(cursor..cursor.checked_add(INDEX_ENTRY_BYTES)?)?;
        let flags = u16::from_be_bytes([header[60], header[61]]);
        cursor += INDEX_ENTRY_BYTES;
        if flags & INDEX_EXTENDED_FLAG != 0 {
            if version < 3 {
                return None;
            }
            cursor += 2;
        }
        if version == MAX_INDEX_VERSION {
            let (stripped, next) = read_offset_varint(bytes, cursor)?;
            cursor = next;
            let end = cursor + bytes.get(cursor..)?.iter().position(|byte| *byte == 0)?;
            if stripped > previous.len() {
                return None;
            }
            let keep = previous.len() - stripped;
            let mut joined = Vec::with_capacity(keep + end - cursor);
            joined.extend_from_slice(&previous.as_bytes()[..keep]);
            joined.extend_from_slice(bytes.get(cursor..end)?);
            previous = String::from_utf8(joined).ok()?;
            cursor = end + 1;
        } else {
            let end = cursor + bytes.get(cursor..)?.iter().position(|byte| *byte == 0)?;
            previous = String::from_utf8(bytes.get(cursor..end)?.to_vec()).ok()?;
            cursor = end + 1;
            let length = cursor - start;
            cursor = start + length.div_ceil(INDEX_ALIGNMENT) * INDEX_ALIGNMENT;
        }
        paths.push(previous.clone());
    }
    // Extensions are followed by the hash of everything before it.
    let end = bytes.len().checked_sub(INDEX_TRAILER_BYTES)?;
    while cursor + INDEX_EXTENSION_HEADER_BYTES <= end {
        let signature = bytes.get(cursor..cursor + 4)?;
        let size = u32::from_be_bytes(bytes.get(cursor + 4..cursor + 8)?.try_into().ok()?) as usize;
        cursor += INDEX_EXTENSION_HEADER_BYTES;
        if signature[0].is_ascii_lowercase() {
            return None;
        }
        cursor += size;
    }
    (cursor == end).then_some(paths)
}

/// Git's offset varint, used by index version 4 path prefixes.
fn read_offset_varint(bytes: &[u8], start: usize) -> Option<(usize, usize)> {
    let mut byte = *bytes.get(start)?;
    let mut cursor = start + 1;
    let mut value = usize::from(byte & 0x7f);
    while byte & 0x80 != 0 {
        byte = *bytes.get(cursor)?;
        cursor += 1;
        value = value.checked_add(1)?.checked_mul(128)? + usize::from(byte & 0x7f);
    }
    Some((value, cursor))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::test_support::TempDir;

    fn index_entry(path: &str) -> Vec<u8> {
        let mut entry = vec![0u8; INDEX_ENTRY_BYTES];
        entry.extend_from_slice(path.as_bytes());
        entry.push(0);
        let padding = (INDEX_ALIGNMENT - (entry.len() % INDEX_ALIGNMENT)) % INDEX_ALIGNMENT;
        entry.extend(std::iter::repeat_n(0u8, padding));
        entry
    }

    /// Real indexes end with the hash of everything before it. The first byte
    /// is a lowercase letter on purpose: a trailer must never be mistaken for
    /// an index extension, which is how real files occasionally broke parsing.
    fn seal(bytes: &mut Vec<u8>) {
        bytes.extend_from_slice(b"deadbeefdeadbeefdead");
    }

    fn index_bytes(version: u32, entries: &[&str]) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&INDEX_SIGNATURE);
        bytes.extend_from_slice(&version.to_be_bytes());
        bytes.extend_from_slice(&(entries.len() as u32).to_be_bytes());
        for entry in entries {
            bytes.extend_from_slice(&index_entry(entry));
        }
        seal(&mut bytes);
        bytes
    }

    #[test]
    fn index_versions_two_and_three_decode_entries() {
        let bytes = index_bytes(2, &["a.py", "dir/b.py"]);
        assert_eq!(
            parse_index(&bytes),
            Some(vec!["a.py".to_string(), "dir/b.py".to_string()])
        );
        let bytes = index_bytes(3, &["a.py"]);
        assert_eq!(parse_index(&bytes), Some(vec!["a.py".to_string()]));
    }

    #[test]
    fn version_four_prefix_compression_is_decoded() {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&INDEX_SIGNATURE);
        bytes.extend_from_slice(&4u32.to_be_bytes());
        bytes.extend_from_slice(&2u32.to_be_bytes());
        for (strip, suffix) in [(0u8, "dir/one.py"), (6, "two.py")] {
            let mut entry = vec![0u8; INDEX_ENTRY_BYTES];
            entry.push(strip);
            entry.extend_from_slice(suffix.as_bytes());
            entry.push(0);
            bytes.extend_from_slice(&entry);
        }
        seal(&mut bytes);
        assert_eq!(
            parse_index(&bytes),
            Some(vec!["dir/one.py".to_string(), "dir/two.py".to_string()])
        );
    }

    #[test]
    fn unsupported_formats_and_extensions_are_rejected() {
        assert_eq!(parse_index(b""), None);
        assert_eq!(parse_index(b"NOPE00000000"), None);
        let mut bytes = index_bytes(2, &["a.py"]);
        bytes[4..8].copy_from_slice(&5u32.to_be_bytes());
        assert_eq!(parse_index(&bytes), None);

        let mut bytes = index_bytes(2, &["a.py"]);
        let trailer = bytes.split_off(bytes.len() - INDEX_TRAILER_BYTES);
        bytes.extend_from_slice(b"sdir");
        bytes.extend_from_slice(&0u32.to_be_bytes());
        bytes.extend(trailer);
        assert_eq!(parse_index(&bytes), None);

        let mut bytes = index_bytes(2, &["a.py"]);
        let trailer = bytes.split_off(bytes.len() - INDEX_TRAILER_BYTES);
        bytes.extend_from_slice(b"TREE");
        bytes.extend_from_slice(&0u32.to_be_bytes());
        bytes.extend(trailer);
        assert_eq!(parse_index(&bytes), Some(vec!["a.py".to_string()]));

        let mut truncated = index_bytes(2, &["a.py"]);
        truncated.truncate(truncated.len() - INDEX_TRAILER_BYTES);
        assert_eq!(parse_index(&truncated), None, "a missing trailer is not an index");
    }

    #[test]
    fn configuration_reads_core_and_extension_values() {
        let temp = TempDir::new("git-config");
        temp.write(".git/config", "[core]\n\texcludesfile = ~/ignore\n\tbare = false\n");
        temp.write(".git/HEAD", "ref: refs/heads/main\n");
        temp.mkdir(".git/objects");
        temp.mkdir(".git/refs");
        let repository = Repository::discover(temp.path()).expect("repository");
        assert_eq!(repository.git_dir(), temp.path().join(".git"));
        let configuration = Configuration::load(repository.git_dir());
        assert_eq!(configuration.value("core", "excludesfile"), Some("~/ignore"));
        assert!(!configuration.is_bare());
        assert!(!configuration.has_foreign_object_format());
        assert_eq!(repository.index_paths(), Some(Vec::new()));
    }

    #[test]
    fn nested_repositories_require_a_readable_git_directory() {
        let temp = TempDir::new("git-index-nested");
        temp.write("plain/file.py", "value = 1\n");
        assert!(!is_nested_repository(&temp.path().join("plain")));

        temp.mkdir("broken/.git");
        assert!(!is_nested_repository(&temp.path().join("broken")));

        temp.write("missing-target/.git", "gitdir: /nonexistent/pristine-git-dir\n");
        assert!(!is_nested_repository(&temp.path().join("missing-target")));

        temp.mkdir("real/.git/objects");
        temp.mkdir("real/.git/refs");
        temp.write("real/.git/HEAD", "ref: refs/heads/main\n");
        assert!(is_nested_repository(&temp.path().join("real")));

        temp.mkdir("invalid-head/.git/objects");
        temp.mkdir("invalid-head/.git/refs");
        temp.write("invalid-head/.git/HEAD", "not a reference\n");
        assert!(!is_nested_repository(&temp.path().join("invalid-head")));
    }
}
