//! Path helpers, metadata snapshots, and the symlink-aware path resolver.
//!
//! This is a faithful port of `pristine/files/paths.py`. It keeps the Python
//! behaviour for pure POSIX path manipulation (parts, names, suffixes,
//! ancestors, normalization) and for forgiving `realpath` resolution of paths
//! that do not exist yet.

use std::cell::RefCell;
use std::env;
use std::fs;
use std::io;
use std::path::Path;

use rustc_hash::FxHashMap;

pub const S_IFMT: u32 = 0o170_000;
pub const S_IFREG: u32 = 0o100_000;
pub const S_IFDIR: u32 = 0o040_000;
pub const S_IFLNK: u32 = 0o120_000;

/// Metadata fields used by the rest of the file pipeline.
///
/// Mirrors the parts of `os.stat_result` that pristine consumes, so it can be
/// cached and copied cheaply.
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
        let mode = if file_type.is_symlink() {
            S_IFLNK
        } else if file_type.is_dir() {
            S_IFDIR
        } else {
            S_IFREG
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

    #[inline]
    pub fn file_type_bits(&self) -> u32 {
        self.mode & S_IFMT
    }

    #[inline]
    pub fn is_file(&self) -> bool {
        self.file_type_bits() == S_IFREG
    }

    #[inline]
    pub fn is_dir(&self) -> bool {
        self.file_type_bits() == S_IFDIR
    }

    #[inline]
    pub fn is_symlink(&self) -> bool {
        self.file_type_bits() == S_IFLNK
    }

    /// `(st_dev, st_ino, st_size, st_mtime_ns, st_ctime_ns)`.
    #[inline]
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

/// `Path.is_file()`: follows symbolic links, `false` on any error.
pub fn is_file(path: impl AsRef<Path>) -> bool {
    fs::metadata(path).is_ok_and(|metadata| metadata.is_file())
}

/// `Path.is_dir()`: follows symbolic links, `false` on any error.
pub fn is_dir(path: impl AsRef<Path>) -> bool {
    fs::metadata(path).is_ok_and(|metadata| metadata.is_dir())
}

/// `Path.exists()`: follows symbolic links, `false` on any error.
pub fn exists(path: impl AsRef<Path>) -> bool {
    fs::metadata(path).is_ok()
}

/// `Path.is_symlink()`: does not follow the link, `false` on any error.
pub fn is_symlink(path: impl AsRef<Path>) -> bool {
    fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_symlink())
}

/// Splits a string at the last occurrence of `separator`.
///
/// Matches Python's `str.rpartition`.
pub fn rpartition(path: &str, separator: char) -> (&str, &str, &str) {
    match path.rfind(separator) {
        Some(index) => (
            &path[..index],
            &path[index..index + separator.len_utf8()],
            &path[index + separator.len_utf8()..],
        ),
        None => ("", "", path),
    }
}

/// Splits a string at the last occurrence of `separator` without keeping it.
///
/// Matches Python's `str.rsplit(separator, 1)` when the separator is present.
pub fn rsplit_once(path: &str, separator: char) -> Option<(&str, &str)> {
    path.rfind(separator)
        .map(|index| (&path[..index], &path[index + separator.len_utf8()..]))
}

/// `os.path.dirname` for POSIX paths.
pub fn dirname(path: &str) -> &str {
    let Some(index) = path.rfind('/') else {
        return "";
    };
    let head = &path[..index + 1];
    if head.is_empty() || head.bytes().all(|byte| byte == b'/') {
        return head;
    }
    head.trim_end_matches('/')
}

/// `os.path.basename` for POSIX paths.
pub fn basename(path: &str) -> &str {
    rsplit_once(path, '/').map_or(path, |(_, name)| name)
}

/// `os.path.join` for POSIX paths.
pub fn join_path(directory: &str, name: &str) -> String {
    if name.starts_with('/') {
        return name.to_string();
    }
    if directory.is_empty() {
        return name.to_string();
    }
    if directory.ends_with('/') {
        format!("{directory}{name}")
    } else {
        format!("{directory}/{name}")
    }
}

/// `os.path.normpath` for POSIX paths.
pub fn normpath(path: &str) -> String {
    if path.is_empty() {
        return ".".to_string();
    }
    let initial_slashes = if path.starts_with("//") && !path.starts_with("///") {
        2
    } else if path.starts_with('/') {
        1
    } else {
        0
    };
    let mut components: Vec<&str> = Vec::new();
    for component in path.split('/') {
        if component.is_empty() || component == "." {
            continue;
        }
        if component != ".."
            || (initial_slashes == 0 && components.is_empty())
            || components.last().is_some_and(|last| *last == "..")
        {
            components.push(component);
        } else if !components.is_empty() {
            components.pop();
        }
    }
    let mut normalized = components.join("/");
    if initial_slashes > 0 {
        normalized = "/".repeat(initial_slashes as usize) + &normalized;
    }
    if normalized.is_empty() {
        ".".to_string()
    } else {
        normalized
    }
}

/// `os.path.abspath` for POSIX paths.
pub fn abspath(path: &str) -> String {
    if path.starts_with('/') {
        return normpath(path);
    }
    normpath(&join_path(&current_dir(), path))
}

/// Resolves a path like `os.path.realpath` with `strict=False`.
///
/// This ports the iterative Python 3.15 implementation: symlinks are resolved
/// component by component, `..` is applied to the resolved prefix (so it
/// traverses link targets), missing components are kept literally, symlink
/// loops keep the link path, and the result is absolute.
pub fn realpath(filename: &str) -> String {
    let mut rest: Vec<Option<String>> = filename
        .trim_end_matches('/')
        .split('/')
        .map(|part| Some(part.to_string()))
        .rev()
        .collect();
    let mut part_count = rest.len();
    let mut path = if filename.starts_with('/') {
        "/".to_string()
    } else {
        current_dir()
    };
    let mut seen: FxHashMap<String, Option<String>> = FxHashMap::default();
    while part_count > 0 {
        let Some(name) = rest.pop().expect("path stack") else {
            let link = rest.pop().flatten().unwrap_or_default();
            seen.insert(link, Some(path.clone()));
            continue;
        };
        part_count -= 1;
        if name.is_empty() || name == "." {
            continue;
        }
        if name == ".." {
            path = match path.rfind('/') {
                Some(0) | None => "/".to_string(),
                Some(index) => path[..index].to_string(),
            };
            continue;
        }
        let newpath = if path == "/" {
            format!("/{name}")
        } else {
            format!("{path}/{name}")
        };
        let is_link = fs::symlink_metadata(&newpath).is_ok_and(|metadata| metadata.file_type().is_symlink());
        if !is_link {
            path = newpath;
            continue;
        }
        if let Some(cached) = seen.get(&newpath) {
            match cached {
                Some(resolved) => {
                    path = resolved.clone();
                }
                None => {
                    path = newpath;
                }
            }
            continue;
        }
        let target = match fs::read_link(&newpath) {
            Ok(target) => target.to_string_lossy().into_owned(),
            Err(_) => {
                path = newpath;
                continue;
            }
        };
        if target.starts_with('/') {
            path = "/".to_string();
        }
        seen.insert(newpath.clone(), None);
        rest.push(Some(newpath));
        rest.push(None);
        let target_parts: Vec<Option<String>> = target.split('/').map(|part| Some(part.to_string())).collect();
        part_count += target_parts.len();
        for part in target_parts.into_iter().rev() {
            rest.push(part);
        }
    }
    path
}

/// Components of a pure POSIX path, matching `PurePosixPath.parts`.
pub fn pure_posix_parts(path: &str) -> Vec<&str> {
    let mut parts: Vec<&str> = Vec::new();
    let mut rest = path;
    if rest.starts_with("//") && !rest.starts_with("///") {
        parts.push("//");
        rest = &rest[2..];
    } else if rest.starts_with('/') {
        parts.push("/");
        rest = rest.trim_start_matches('/');
    }
    for part in rest.split('/') {
        if !part.is_empty() && part != "." {
            parts.push(part);
        }
    }
    parts
}

/// String form of a path with `PurePosixPath` normalization: redundant
/// separators and `.` components are removed, `..` is kept.
pub fn pure_path_string(path: &str) -> String {
    let parts = pure_posix_parts(path);
    if parts.is_empty() {
        return ".".to_string();
    }
    let mut normalized = String::new();
    for (index, part) in parts.iter().enumerate() {
        if index == 0 && (*part == "/" || *part == "//") {
            normalized.push_str(part);
        } else {
            if !normalized.is_empty() && !normalized.ends_with('/') {
                normalized.push('/');
            }
            normalized.push_str(part);
        }
    }
    normalized
}

/// Final component of a path, matching `PurePath.name`.
pub fn python_name(path: &str) -> &str {
    match pure_posix_parts(path).last() {
        Some(part) if *part != "/" && *part != "//" => part,
        _ => "",
    }
}

/// Final component's last suffix including the leading dot, matching
/// `PurePath.suffix` in Python 3.14+.
pub fn python_suffix(name: &str) -> &str {
    let stripped = name.trim_start_matches('.');
    match stripped.rfind('.') {
        Some(index) => &stripped[index..],
        None => "",
    }
}

/// `paths.is_ancestor`.
pub fn is_ancestor(first: &str, second: &str) -> bool {
    if first.contains("//") || second.contains("//") || first.starts_with("./") || second.starts_with("./") {
        let first_parts = pure_posix_parts(first);
        let second_parts = pure_posix_parts(second);
        return first_parts.len() < second_parts.len() && second_parts[..first_parts.len()] == first_parts[..];
    }
    let a = if first == "/" { "/" } else { first.trim_end_matches('/') };
    let b = if second == "/" {
        "/"
    } else {
        second.trim_end_matches('/')
    };
    if a.is_empty() || a == "." {
        return !b.is_empty() && b != ".";
    }
    if a == "/" {
        return b.chars().count() > 1 && b.starts_with('/');
    }
    let prefix_length = a.chars().count();
    b.chars().count() > prefix_length && b.chars().nth(prefix_length) == Some('/') && b.starts_with(a)
}

/// Current working directory as a lossy string (`os.getcwd()`).
pub fn current_dir() -> String {
    env::current_dir().map_or_else(|_| ".".to_string(), |path| path.to_string_lossy().into_owned())
}

fn resolve_child(directory: &str, name: &str) -> String {
    if name == ".." {
        return dirname(directory).to_string();
    }
    if name.is_empty() || name == "." {
        return directory.to_string();
    }
    let candidate = format!("{}/{}", directory.trim_end_matches('/'), name);
    if Path::new(&candidate).is_symlink() {
        realpath(&candidate)
    } else {
        candidate
    }
}

/// Caching, symlink-aware resolver used during discovery.
///
/// The Python version mutates a dictionary; the Rust version hides that behind
/// a `RefCell` so callers can share `&PathResolver`.
#[derive(Debug, Clone, Default)]
pub struct PathResolver {
    directories: RefCell<FxHashMap<String, String>>,
    cache_ancestors: bool,
}

impl PathResolver {
    pub fn new() -> Self {
        Self {
            directories: RefCell::new(FxHashMap::default()),
            cache_ancestors: false,
        }
    }

    pub fn with_cache_ancestors() -> Self {
        Self {
            directories: RefCell::new(FxHashMap::default()),
            cache_ancestors: true,
        }
    }

    /// `PathResolver(cache_ancestors=True, canonical=cwd)`.
    pub fn canonical(cwd: &str) -> Self {
        let mut directories = FxHashMap::default();
        directories.insert(cwd.to_string(), cwd.to_string());
        Self {
            directories: RefCell::new(directories),
            cache_ancestors: true,
        }
    }

    pub fn resolve_dir(&self, directory: &str) -> String {
        if let Some(real) = self.directories.borrow().get(directory) {
            return real.clone();
        }
        if !self.cache_ancestors {
            let real = realpath(directory);
            self.directories
                .borrow_mut()
                .insert(directory.to_string(), real.clone());
            return real;
        }
        let mut pending: Vec<(String, String)> = Vec::new();
        let mut current = directory.to_string();
        let mut real = loop {
            if let Some(found) = self.directories.borrow().get(current.as_str()) {
                break found.clone();
            }
            let (parent, separator, name) = rpartition(&current, '/');
            if name.is_empty() || separator.is_empty() {
                let real = realpath(&current);
                self.directories.borrow_mut().insert(current.clone(), real.clone());
                break real;
            }
            pending.push((current.clone(), name.to_string()));
            current = if parent.is_empty() {
                separator.to_string()
            } else {
                parent.to_string()
            };
        };
        for (path, name) in pending.into_iter().rev() {
            real = resolve_child(&real, &name);
            self.directories.borrow_mut().insert(path, real.clone());
        }
        real
    }

    pub fn resolve(
        &self,
        location: &str,
        symlink: Option<bool>,
        stats: Option<&mut FxHashMap<String, FileStat>>,
    ) -> String {
        let (directory, separator, name) = rpartition(location, '/');
        let base = self.resolve_dir(if directory.is_empty() { separator } else { directory });
        let candidate = if base == directory && directory != separator {
            location.to_string()
        } else {
            join_path(&base, name)
        };
        let symlink = match symlink {
            Some(value) => value,
            None => record_link(&candidate, stats),
        };
        if symlink { realpath(&candidate) } else { candidate }
    }

    /// Resolves while recording a regular file's metadata in the active
    /// `fresh_file_stats` context, matching the Python resolver's `stats=`
    /// argument.
    pub fn resolve_recorded(&self, location: &str) -> String {
        let (directory, separator, name) = rpartition(location, '/');
        let base = self.resolve_dir(if directory.is_empty() { separator } else { directory });
        let candidate = if base == directory && directory != separator {
            location.to_string()
        } else {
            join_path(&base, name)
        };
        let symlink = match fs::symlink_metadata(&candidate) {
            Ok(metadata) => {
                let stat = FileStat::from_metadata(&metadata);
                if stat.is_file() {
                    record_discovered_file_stat(&candidate, stat);
                }
                stat.is_symlink()
            }
            Err(_) => false,
        };
        if symlink { realpath(&candidate) } else { candidate }
    }
}

fn record_link(path: &str, stats: Option<&mut FxHashMap<String, FileStat>>) -> bool {
    let Some(stats) = stats else {
        return Path::new(path).is_symlink();
    };
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            let stat = FileStat::from_metadata(&metadata);
            if stat.is_file() {
                stats.insert(path.to_string(), stat);
            }
            stat.is_symlink()
        }
        Err(_) => false,
    }
}

thread_local! {
    static FRESH_STATS: RefCell<Option<FxHashMap<String, FileStat>>> = const { RefCell::new(None) };
    static RESOLVER: RefCell<Option<(String, PathResolver)>> = const { RefCell::new(None) };
}

/// Restores the previous fresh-stat context on drop.
pub struct FreshFileStatsGuard {
    previous_stats: Option<FxHashMap<String, FileStat>>,
    previous_resolver: Option<(String, PathResolver)>,
}

impl Drop for FreshFileStatsGuard {
    fn drop(&mut self) {
        let stats = self.previous_stats.take();
        FRESH_STATS.with(|cell| *cell.borrow_mut() = stats);
        let resolver = self.previous_resolver.take();
        RESOLVER.with(|cell| *cell.borrow_mut() = resolver);
    }
}

/// Opens a fresh-metadata context (`paths.fresh_file_stats`).
pub fn fresh_file_stats() -> FreshFileStatsGuard {
    let previous_stats = FRESH_STATS.with(|cell| cell.borrow_mut().replace(FxHashMap::default()));
    let cwd = current_dir();
    let previous_resolver =
        RESOLVER.with(|cell| cell.borrow_mut().replace((cwd.clone(), PathResolver::canonical(&cwd))));
    FreshFileStatsGuard {
        previous_stats,
        previous_resolver,
    }
}

/// Metadata recorded for a path in the active fresh-stat context.
pub fn discovered_file_stat(path: &str) -> Option<FileStat> {
    FRESH_STATS.with(|cell| cell.borrow().as_ref().and_then(|stats| stats.get(path).copied()))
}

/// Snapshot of the active fresh-stat map, if any.
pub fn discovered_file_stats() -> Option<FxHashMap<String, FileStat>> {
    FRESH_STATS.with(|cell| cell.borrow().clone())
}

/// Records metadata for a path when a fresh-stat context is active.
pub fn record_discovered_file_stat(path: &str, stat: FileStat) {
    FRESH_STATS.with(|cell| {
        if let Some(stats) = cell.borrow_mut().as_mut() {
            stats.insert(path.to_string(), stat);
        }
    });
}

/// Resolver shared with an active fresh-stat context, for the same working
/// directory; otherwise a new ancestor-caching resolver.
pub fn discovery_resolver(cwd: &str) -> PathResolver {
    RESOLVER.with(|cell| match cell.borrow().as_ref() {
        Some((captured, resolver)) if captured == cwd => resolver.clone(),
        _ => PathResolver::with_cache_ancestors(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::test_support::TempDir;

    #[test]
    fn python_names_and_suffixes_match_pathlib() {
        let cases = [
            ("foo.py", "foo.py", ".py"),
            ("foo.min.js", "foo.min.js", ".js"),
            (".bashrc", ".bashrc", ""),
            ("foo.", "foo.", "."),
            ("foo..", "foo..", "."),
            ("a.b.", "a.b.", "."),
            (".env", ".env", ""),
            ("a.tar.gz", "a.tar.gz", ".gz"),
            ("a..b", "a..b", ".b"),
            (".a.b", ".a.b", ".b"),
            ("a/.b.c", ".b.c", ".c"),
            ("a.b/c", "c", ""),
            ("", "", ""),
            (".", "", ""),
            ("..", "..", ""),
            ("...", "...", ""),
            ("a/.", "a", ""),
            ("a//b", "b", ""),
            ("a/b/", "b", ""),
            ("/", "", ""),
            ("//", "", ""),
            ("//a/b", "b", ""),
            ("./a", "a", ""),
        ];
        for (path, name, suffix) in cases {
            assert_eq!(python_name(path), name, "name of {path:?}");
            assert_eq!(python_suffix(python_name(path)), suffix, "suffix of {path:?}");
        }
    }

    #[test]
    fn pure_path_strings_match_pathlib_normalization() {
        let cases = [
            ("a/./b", "a/b"),
            ("./a", "a"),
            ("a//b", "a/b"),
            ("a/../b", "a/../b"),
            ("../a", "../a"),
            ("a/b/", "a/b"),
            ("", "."),
            (".", "."),
            ("/a/../b", "/a/../b"),
            ("//a", "//a"),
            ("///a", "/a"),
            ("a/./../b", "a/../b"),
        ];
        for (path, expected) in cases {
            assert_eq!(pure_path_string(path), expected, "{path}");
        }
    }

    #[test]
    fn ancestor_checks_cover_special_forms() {
        assert!(is_ancestor("/a", "/a/b"));
        assert!(is_ancestor("/a/", "/a/b"));
        assert!(is_ancestor("/", "/a"));
        assert!(!is_ancestor("/", "/"));
        assert!(!is_ancestor("/a", "/ab"));
        assert!(is_ancestor(".", "a"));
        assert!(!is_ancestor(".", "."));
        assert!(!is_ancestor("", ""));
        assert!(is_ancestor("a", "a/b"));
        assert!(!is_ancestor("a", "a"));
        assert!(is_ancestor("./a", "./a/b"));
        assert!(is_ancestor("//a", "//a/b"));
        assert!(!is_ancestor("//a", "//ab"));
        assert!(!is_ancestor("/a", "//a/b"));
        assert!(is_ancestor("/é", "/é/x"));
        assert!(!is_ancestor("/é", "/éx"));
        assert!(!is_ancestor("/é", "/ê/x"));
    }

    #[test]
    fn normpath_matches_posix_rules() {
        assert_eq!(normpath(""), ".");
        assert_eq!(normpath("/"), "/");
        assert_eq!(normpath("//"), "//");
        assert_eq!(normpath("///a"), "/a");
        assert_eq!(normpath("a/./b/../c"), "a/c");
        assert_eq!(normpath("../a"), "../a");
        assert_eq!(normpath("a/.."), ".");
        assert_eq!(normpath("a//b"), "a/b");
    }

    #[test]
    fn realpath_resolves_symlinked_directories_and_files() {
        let temp = TempDir::new("realpath");
        temp.mkdir("target");
        temp.write("target/file.py", "value = 1\n");
        temp.mkdir("nested");
        temp.symlink("nested/link", temp.path().join("target"));
        temp.symlink("nested/file-link", temp.path().join("target/file.py"));

        let linked_dir = temp.path().join("nested/link");
        assert_eq!(
            realpath(&linked_dir.to_string_lossy()),
            temp.path().join("target").to_string_lossy()
        );

        let linked_file = temp.path().join("nested/file-link");
        assert_eq!(
            realpath(&linked_file.to_string_lossy()),
            temp.path().join("target/file.py").to_string_lossy()
        );

        let missing = temp.path().join("nested/link/missing/./x/../y");
        assert_eq!(
            realpath(&missing.to_string_lossy()),
            temp.path().join("target/missing/y").to_string_lossy()
        );
    }

    #[test]
    fn realpath_keeps_missing_paths_and_detects_loops() {
        let temp = TempDir::new("realpath-loop");
        temp.symlink("loop", temp.path().join("loop"));
        let looped = temp.path().join("loop/file.py");
        let resolved = realpath(&looped.to_string_lossy());
        assert!(resolved.starts_with(temp.path().to_string_lossy().as_ref()));

        let missing = temp.path().join("does/not/exist.py");
        assert_eq!(realpath(&missing.to_string_lossy()), missing.to_string_lossy());
    }

    #[test]
    fn resolver_caches_ancestors_and_children() {
        let temp = TempDir::new("resolver");
        temp.mkdir("a/b");
        temp.symlink("a/b/link", temp.path().join("a"));

        let resolver = PathResolver::with_cache_ancestors();
        let base = temp.path().join("a/b/link");
        let resolved = resolver.resolve_dir(&base.to_string_lossy());
        assert_eq!(resolved, temp.path().join("a").to_string_lossy());

        let twice = resolver.resolve_dir(&base.to_string_lossy());
        assert_eq!(resolved, twice);

        let file = base.join("b/file.py");
        let candidate = resolver.resolve(&file.to_string_lossy(), None, None);
        assert_eq!(candidate, temp.path().join("a/b/file.py").to_string_lossy());
    }

    #[test]
    fn fresh_file_stats_records_resolved_regular_files() {
        let temp = TempDir::new("fresh-stats");
        temp.write("plain.py", "value = 1\n");
        temp.symlink("link.py", temp.path().join("plain.py"));

        let cwd = temp.path().to_string_lossy().into_owned();
        let plain = temp.path().join("plain.py").to_string_lossy().into_owned();
        let guard = fresh_file_stats();
        let resolver = discovery_resolver(&cwd);
        let resolved = resolver.resolve_recorded(&plain);
        assert_eq!(resolved, plain);
        let stat = discovered_file_stat(&plain).expect("recorded");
        assert!(stat.is_file());
        assert!(
            resolver
                .resolve_recorded(&temp.path().join("link.py").to_string_lossy())
                .ends_with("plain.py")
        );
        assert!(discovered_file_stats().is_some());
        drop(guard);
        assert!(discovered_file_stats().is_none());
    }
}
