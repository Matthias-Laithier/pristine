//! File discovery: git-listed files, filesystem fallback walking, excludes,
//! changed-file scoping, and missing-path reporting.
//!
//! Port of `pristine/files/discovery.py`. Exclude patterns are translated the
//! same way as Python's `glob.translate(..., recursive=True,
//! include_hidden=True, seps="/")`, then every pattern also matches
//! `pattern/**`.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::files::git;
use crate::files::path_roles::{CACHE_DIRECTORIES, VENDORED_DIRECTORIES, is_cache, is_vendored};
use crate::files::paths::{
    FileStat, PathResolver, current_dir, discovery_resolver, is_dir, is_file, join_path, pure_path_string, realpath,
    record_discovered_file_stat,
};

pub static IGNORED_DIRECTORY_NAMES: LazyLock<FxHashSet<&'static str>> = LazyLock::new(|| {
    VENDORED_DIRECTORIES
        .iter()
        .copied()
        .chain(CACHE_DIRECTORIES.iter().copied())
        .collect()
});

/// Compiled exclude matcher; an empty pattern list never matches.
#[derive(Debug, Clone)]
pub struct ExcludeMatcher {
    regex: Option<Regex>,
}

impl ExcludeMatcher {
    pub fn is_match(&self, path: &str) -> bool {
        self.regex.as_ref().is_some_and(|regex| regex.is_match(path))
    }

    pub fn pattern(&self) -> Option<&str> {
        self.regex.as_ref().map(Regex::as_str)
    }
}

fn escape_special(character: char) -> String {
    match character {
        '(' | ')' | '[' | ']' | '{' | '}' | '?' | '*' | '+' | '-' | '|' | '^' | '$' | '\\' | '.' | '&' | '~' | '#'
        | ' ' => format!("\\{character}"),
        '\t' => "\\t".to_string(),
        '\n' => "\\n".to_string(),
        '\r' => "\\r".to_string(),
        '\u{b}' => "\\x0b".to_string(),
        '\u{c}' => "\\x0c".to_string(),
        _ => character.to_string(),
    }
}

fn translate_segment(pattern: &str) -> String {
    let characters: Vec<char> = pattern.chars().collect();
    let length = characters.len();
    let mut translated = String::new();
    let mut index = 0;
    while index < length {
        let character = characters[index];
        index += 1;
        match character {
            '*' => {
                translated.push_str("[^/]*");
                while index < length && characters[index] == '*' {
                    index += 1;
                }
            }
            '?' => translated.push_str("[^/]"),
            '[' => {
                let mut end = index;
                if end < length && characters[end] == '!' {
                    end += 1;
                }
                if end < length && characters[end] == ']' {
                    end += 1;
                }
                while end < length && characters[end] != ']' {
                    end += 1;
                }
                if end >= length {
                    translated.push_str("\\[");
                    continue;
                }
                let mut stuff: String = characters[index..end].iter().collect();
                if !stuff.contains('-') {
                    stuff = stuff.replace('\\', "\\\\");
                } else {
                    let mut chunk_start = index;
                    let mut chunks: Vec<String> = Vec::new();
                    let mut cursor = if characters[index] == '!' { index + 2 } else { index + 1 };
                    loop {
                        let mut found = None;
                        let mut scan = cursor;
                        while scan < end {
                            if characters[scan] == '-' {
                                found = Some(scan);
                                break;
                            }
                            scan += 1;
                        }
                        let Some(hyphen) = found else {
                            break;
                        };
                        chunks.push(characters[chunk_start..hyphen].iter().collect());
                        chunk_start = hyphen + 1;
                        cursor = hyphen + 3;
                    }
                    let chunk: String = characters[chunk_start..end].iter().collect();
                    if chunk.is_empty() {
                        if let Some(last) = chunks.last_mut() {
                            last.push('-');
                        }
                    } else {
                        chunks.push(chunk);
                    }
                    let mut position = chunks.len();
                    while position > 1 {
                        position -= 1;
                        let previous = &chunks[position - 1];
                        let current = &chunks[position];
                        if let (Some(previous_last), Some(current_first)) =
                            (previous.chars().next_back(), current.chars().next())
                        {
                            if previous_last > current_first {
                                let mut merged: String = previous.chars().take(previous.chars().count() - 1).collect();
                                merged.extend(current.chars().skip(1));
                                chunks[position - 1] = merged;
                                chunks.remove(position);
                            }
                        }
                    }
                    stuff = chunks
                        .iter()
                        .map(|chunk| chunk.replace('\\', "\\\\").replace('-', "\\-"))
                        .collect::<Vec<_>>()
                        .join("-");
                }
                index = end + 1;
                if stuff.is_empty() {
                    translated.push_str("[^\\s\\S]");
                } else if stuff == "!" {
                    translated.push('.');
                } else {
                    let mut stuff = stuff.replace('&', "\\&").replace('~', "\\~").replace('|', "\\|");
                    if let Some(rest) = stuff.strip_prefix('!') {
                        stuff = format!("^{rest}");
                    } else if stuff.starts_with('^') || stuff.starts_with('[') {
                        stuff = format!("\\{stuff}");
                    }
                    translated.push('[');
                    translated.push_str(&stuff);
                    translated.push(']');
                }
            }
            _ => translated.push_str(&escape_special(character)),
        }
    }
    translated
}

/// Python's `glob.translate(pattern, recursive=True, include_hidden=True,
/// seps="/")`, returning a full-match regex string.
pub fn glob_translate(pattern: &str) -> String {
    const ONE_LAST_SEGMENT: &str = "[^/]+";
    const ONE_SEGMENT: &str = "[^/]+/";
    const ANY_SEGMENTS: &str = "(?:.+/)?";
    const ANY_LAST_SEGMENTS: &str = ".*";

    let parts: Vec<&str> = pattern.split('/').collect();
    let last = parts.len() - 1;
    let mut translated = String::new();
    for (index, part) in parts.iter().enumerate() {
        if *part == "*" {
            translated.push_str(if index < last { ONE_SEGMENT } else { ONE_LAST_SEGMENT });
        } else if *part == "**" {
            if index < last {
                if parts[index + 1] != "**" {
                    translated.push_str(ANY_SEGMENTS);
                }
            } else {
                translated.push_str(ANY_LAST_SEGMENTS);
            }
        } else {
            if !part.is_empty() {
                translated.push_str(&translate_segment(part));
            }
            if index < last {
                translated.push('/');
            }
        }
    }
    format!("(?s:{translated})\\z")
}

/// `discovery.exclude_matcher`.
pub fn exclude_matcher(patterns: &[String]) -> ExcludeMatcher {
    let cleaned: Vec<&str> = patterns
        .iter()
        .map(|pattern| pattern.trim_end_matches('/'))
        .filter(|pattern| !pattern.is_empty())
        .collect();
    if cleaned.is_empty() {
        return ExcludeMatcher { regex: None };
    }
    let mut variants: Vec<String> = Vec::with_capacity(cleaned.len() * 2);
    for pattern in cleaned {
        variants.push(glob_translate(pattern));
        variants.push(glob_translate(&format!("{pattern}/**")));
    }
    let combined = format!(r"\A(?:{})", variants.join("|"));
    let regex = Regex::new(&combined).expect("exclude matcher pattern");
    ExcludeMatcher { regex: Some(regex) }
}

/// `discovery.is_excluded`.
pub fn is_excluded(shown_path: &str, patterns: &[String]) -> bool {
    exclude_matcher(patterns).is_match(shown_path)
}

fn path_string(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn ignored_parent(parent: &str) -> bool {
    parent.split('/').any(|part| IGNORED_DIRECTORY_NAMES.contains(part))
}

fn listed_file(probe: &str, shown: &str, resolve: bool) -> Option<String> {
    let metadata = fs::symlink_metadata(probe).ok()?;
    let stat = FileStat::from_metadata(&metadata);
    if stat.is_file() {
        record_discovered_file_stat(shown, stat);
        return Some(shown.to_string());
    }
    if stat.is_symlink() && is_file(probe) {
        return Some(if resolve { realpath(shown) } else { shown.to_string() });
    }
    None
}

fn listed_prefix(root: &str, parent: &str, resolver: Option<&PathResolver>) -> String {
    if ignored_parent(parent) {
        return String::new();
    }
    let base = if parent.is_empty() {
        let trimmed = root.trim_end_matches('/');
        if trimmed.is_empty() {
            "/".to_string()
        } else {
            trimmed.to_string()
        }
    } else {
        format!("{root}{parent}")
    };
    let base = match resolver {
        Some(resolver) => resolver.resolve_dir(&base),
        None => base,
    };
    format!("{}/", base.trim_end_matches('/'))
}

fn listed_file_strings(
    directory: &Path,
    targets: &[String],
    resolver: Option<&PathResolver>,
    current: &str,
) -> Option<Vec<String>> {
    let names = git::ls_files_with_paths(directory, &git::UNIGNORED_FILES, targets)?;
    let directory_string = path_string(directory);
    let root = format!("{}/", directory_string.trim_end_matches('/'));
    let relative_probe = directory_string == current;
    let mut prefixes: FxHashMap<String, String> = FxHashMap::default();
    let mut probe = String::new();
    let mut files: Vec<String> = Vec::with_capacity(names.len());
    for name in names {
        let (parent, basename) = match name.rfind('/') {
            Some(index) => (&name[..index], &name[index + 1..]),
            None => ("", name.as_str()),
        };
        if !prefixes.contains_key(parent) {
            let prefix = listed_prefix(&root, parent, resolver);
            prefixes.insert(parent.to_string(), prefix);
        }
        let Some(prefix) = prefixes.get(parent).map(String::as_str) else {
            continue;
        };
        if prefix.is_empty() {
            continue;
        }
        let shown = match resolver {
            Some(_) => format!("{prefix}{basename}"),
            None => format!("{root}{name}"),
        };
        probe.clear();
        if relative_probe {
            probe.push_str(&name);
        } else {
            probe.push_str(&root);
            probe.push_str(&name);
        }
        if let Some(file) = listed_file(&probe, &shown, resolver.is_some()) {
            files.push(file);
        }
    }
    Some(files)
}

fn scan_directory(base: &str, files: &mut Vec<String>, pending: &mut Vec<String>) {
    let Ok(entries) = fs::read_dir(base) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with('.') {
            continue;
        }
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_dir() {
            if !IGNORED_DIRECTORY_NAMES.contains(name.as_ref()) {
                pending.push(entry.path().to_string_lossy().into_owned());
            }
        } else if fs::metadata(entry.path()).is_ok_and(|metadata| metadata.is_file()) {
            files.push(entry.path().to_string_lossy().into_owned());
        }
    }
}

fn walked_file_strings(directory: &Path) -> Vec<String> {
    let mut files: Vec<String> = Vec::new();
    let mut pending: Vec<String> = vec![path_string(directory)];
    while let Some(base) = pending.pop() {
        scan_directory(&base, &mut files, &mut pending);
    }
    files
}

/// `discovery.walked_files`.
pub fn walked_files(directory: &Path) -> Vec<PathBuf> {
    walked_file_strings(directory)
        .into_iter()
        .map(|file| PathBuf::from(pure_path_string(&file)))
        .collect()
}

/// `discovery.expand`.
pub fn expand(path: &Path) -> Vec<PathBuf> {
    if is_file(path) {
        return vec![PathBuf::from(pure_path_string(&path_string(path)))];
    }
    let listed = if is_dir(path) {
        listed_file_strings(path, &[], None, "")
    } else {
        Some(Vec::new())
    };
    match listed {
        Some(listed) => listed
            .into_iter()
            .map(|file| PathBuf::from(pure_path_string(&file)))
            .collect(),
        None => walked_files(path),
    }
}

struct Partitioned {
    files: Vec<String>,
    groups: Vec<(PathBuf, Vec<(PathBuf, String)>)>,
    ungrouped: Vec<PathBuf>,
}

fn partition_paths(paths: &[PathBuf]) -> Partitioned {
    let mut files: Vec<String> = Vec::new();
    let mut groups: Vec<(PathBuf, Vec<(PathBuf, String)>)> = Vec::new();
    let mut ungrouped: Vec<PathBuf> = Vec::new();
    for path in paths {
        if is_file(path) {
            files.push(path_string(path));
            continue;
        }
        if !is_dir(path) {
            continue;
        }
        let resolved = PathBuf::from(realpath(&path_string(path)));
        let Some(root) = git::repository_root(&resolved) else {
            ungrouped.push(path.clone());
            continue;
        };
        let relative = if resolved == root {
            ".".to_string()
        } else {
            resolved.strip_prefix(&root).map_or_else(
                |_| path_string(&resolved),
                |relative| relative.to_string_lossy().into_owned(),
            )
        };
        match groups.iter_mut().find(|(group_root, _)| *group_root == root) {
            Some((_, entries)) => entries.push((path.clone(), relative)),
            None => groups.push((root, vec![(path.clone(), relative)])),
        }
    }
    Partitioned {
        files,
        groups,
        ungrouped,
    }
}

fn resolve_paths<S: AsRef<Path>>(files: &[S], current: &str, resolver: &PathResolver) -> Vec<String> {
    files
        .iter()
        .map(|file| {
            let location = join_path(current, &file.as_ref().to_string_lossy());
            resolver.resolve_recorded(&location)
        })
        .collect()
}

fn expand_all(paths: &[PathBuf], current: &str) -> Vec<String> {
    let partitioned = partition_paths(paths);
    let resolver = discovery_resolver(current);
    let mut resolved: Vec<String> = Vec::new();
    let mut ungrouped = partitioned.ungrouped;
    for (root, entries) in partitioned.groups {
        let targets: Vec<String> = if entries.iter().any(|(_, relative)| relative == ".") {
            Vec::new()
        } else {
            let mut seen: FxHashSet<&str> = FxHashSet::default();
            entries
                .iter()
                .filter_map(|(_, relative)| {
                    if seen.insert(relative.as_str()) {
                        Some(relative.clone())
                    } else {
                        None
                    }
                })
                .collect()
        };
        match listed_file_strings(&root, &targets, Some(&resolver), current) {
            Some(listed) => resolved.extend(listed),
            None => ungrouped.extend(entries.into_iter().map(|(path, _)| path)),
        }
    }
    let mut files = partitioned.files;
    for directory in &ungrouped {
        files.extend(walked_file_strings(directory));
    }
    resolved.extend(resolve_paths(&files, current, &resolver));
    resolved
}

/// `discovery.relative_to`.
pub fn relative_to(resolved: &str, current: &str) -> String {
    if resolved == current {
        ".".to_string()
    } else {
        let prefix = format!("{}/", current.trim_end_matches('/'));
        resolved.strip_prefix(&prefix).unwrap_or(resolved).to_string()
    }
}

/// `discovery.display_path`.
pub fn display_path(path: &Path) -> String {
    relative_to(&realpath(&path_string(path)), &current_dir())
}

/// `discovery.display_paths`.
pub fn display_paths<S: AsRef<Path>>(files: &[S]) -> Vec<String> {
    let current = current_dir();
    resolve_paths(files, &current, &PathResolver::new())
        .into_iter()
        .map(|path| relative_to(&path, &current))
        .collect()
}

/// `discovery.missing_paths`.
pub fn missing_paths(paths: &[PathBuf]) -> Vec<String> {
    paths
        .iter()
        .filter(|path| !is_file(path) && !is_dir(path))
        .map(|path| display_path(path))
        .collect()
}

/// `discovery.discover_files`.
pub fn discover_files(paths: &[PathBuf], excludes: &[String]) -> Vec<String> {
    let current = current_dir();
    let prefix = format!("{}/", current.trim_end_matches('/'));
    let matcher = exclude_matcher(excludes);
    let mut shown: Vec<String> = Vec::new();
    for file in expand_all(paths, &current) {
        let shown_path = if file == current {
            ".".to_string()
        } else {
            file.strip_prefix(&prefix).unwrap_or(&file).to_string()
        };
        if !matcher.is_match(&shown_path) {
            shown.push(shown_path);
        }
    }
    shown.sort_unstable();
    shown.dedup();
    shown
}

fn changed_anchor(paths: &[PathBuf]) -> PathBuf {
    paths.iter().find(|path| path.exists()).map_or_else(
        || PathBuf::from("."),
        |path| {
            if is_dir(path) {
                path.clone()
            } else {
                let parent = path.parent().unwrap_or(Path::new(""));
                if parent.as_os_str().is_empty() {
                    PathBuf::from(".")
                } else {
                    parent.to_path_buf()
                }
            }
        },
    )
}

/// `discovery.discover_changed_files`.
pub fn discover_changed_files(paths: &[PathBuf], excludes: &[String], base: Option<&str>) -> Option<Vec<String>> {
    let anchor = changed_anchor(paths);
    let changed = git::changed_files(&anchor, base)?;
    let root = git::repository_root(&anchor);
    let mut kept: Vec<PathBuf> = Vec::new();
    for file in changed {
        let relative = match root.as_ref() {
            Some(root) if file.starts_with(root) => file.strip_prefix(root).unwrap_or(&file).to_path_buf(),
            _ => file.clone(),
        };
        if !is_vendored(&relative) && !is_cache(&relative) {
            kept.push(file);
        }
    }
    let matcher = exclude_matcher(excludes);
    let mut shown: FxHashSet<String> = display_paths(&kept)
        .into_iter()
        .filter(|path| !matcher.is_match(path))
        .collect();
    if !paths.is_empty() {
        let discovered: FxHashSet<String> = discover_files(paths, excludes).into_iter().collect();
        shown.retain(|path| discovered.contains(path));
    }
    let mut result: Vec<String> = shown.into_iter().collect();
    result.sort();
    Some(result)
}

/// `discovery.discover_changed_lines`.
pub fn discover_changed_lines(
    paths: &[PathBuf],
    base: Option<&str>,
) -> Option<std::collections::BTreeMap<String, Option<BTreeSet<u32>>>> {
    let anchor = changed_anchor(paths);
    let raw = git::changed_line_ranges(&anchor, base)?;
    let files: Vec<PathBuf> = raw.iter().map(|(path, _)| path.clone()).collect();
    let displayed = display_paths(&files);
    let mut ranges = std::collections::BTreeMap::new();
    for (name, (_, lines)) in displayed.into_iter().zip(raw) {
        ranges.insert(name, lines.map(|lines| lines.into_iter().collect::<BTreeSet<u32>>()));
    }
    Some(ranges)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::test_support::{TempDir, commit_all, git, git_available, init_repo, with_current_dir};

    fn patterns(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_string()).collect()
    }

    #[test]
    fn glob_translation_matches_python_output() {
        let cases = [
            ("vendor", r"(?s:vendor)\z"),
            ("vendor/**", r"(?s:vendor/.*)\z"),
            ("*.py", r"(?s:[^/]*\.py)\z"),
            ("src/*/app.py", r"(?s:src/[^/]+/app\.py)\z"),
            ("a/**/b", r"(?s:a/(?:.+/)?b)\z"),
            ("**/*.py", r"(?s:(?:.+/)?[^/]*\.py)\z"),
            ("a[b-d]e", r"(?s:a[b-d]e)\z"),
            ("a[!b]", r"(?s:a[^b])\z"),
            ("a[^b]", r"(?s:a[\^b])\z"),
            ("a[]]", r"(?s:a[]])\z"),
            ("a[b", r"(?s:a\[b)\z"),
            (r"a\*b", r"(?s:a\\[^/]*b)\z"),
            ("a?b", r"(?s:a[^/]b)\z"),
            ("a**b", r"(?s:a[^/]*b)\z"),
            ("a-c-e", r"(?s:a\-c\-e)\z"),
            ("[a&&b]", r"(?s:[a\&\&b])\z"),
            ("[z-a]", r"(?s:[^\s\S])\z"),
            ("my file", r"(?s:my\ file)\z"),
            ("**", r"(?s:.*)\z"),
        ];
        for (pattern, expected) in cases {
            assert_eq!(glob_translate(pattern), expected, "{pattern}");
        }
    }

    #[test]
    fn exclude_matcher_handles_empty_patterns_and_trailing_slashes() {
        assert!(!is_excluded("src/app.py", &patterns(&["", "/"])));
        assert!(is_excluded("dist/bundle.js", &patterns(&["dist/"])));
        assert!(is_excluded("vendor/lib.py", &patterns(&["vendor"])));
        assert!(is_excluded("vendor/deep/lib.py", &patterns(&["vendor"])));
        assert!(!is_excluded("vendorx/lib.py", &patterns(&["vendor"])));
        assert!(is_excluded("generated/a/b.py", &patterns(&["generated/**"])));
        assert!(!is_excluded("generated", &patterns(&["generated/**"])));
        assert!(is_excluded(".hidden/a.py", &patterns(&["**/*.py"])));
        assert!(!is_excluded("src/a/b.py", &patterns(&["src/*/app.py"])));
        assert!(is_excluded("src/a/app.py", &patterns(&["src/*/app.py"])));
        assert!(is_excluded("my file.py", &patterns(&["my file.py"])));
        assert_eq!(
            exclude_matcher(&patterns(&["dist"])).pattern(),
            Some(r"\A(?:(?s:dist)\z|(?s:dist/.*)\z)")
        );
    }

    #[test]
    fn fallback_walking_skips_hidden_vendored_and_cached_directories() {
        let temp = TempDir::new("walk");
        for name in [
            "src/app.py",
            "src/.hidden/ignored.py",
            "src/.hidden-file",
            "src/vendor/ignored.py",
            "src/__pycache__/ignored.py",
            "files/vendor",
            "files/node_modules",
            "files/__pycache__",
        ] {
            temp.write(name, "content");
        }
        with_current_dir(temp.path(), || {
            assert_eq!(
                discover_files(&[PathBuf::from(".")], &[]),
                ["files/__pycache__", "files/node_modules", "files/vendor", "src/app.py"]
            );
            assert_eq!(
                discover_files(
                    &[
                        PathBuf::from("src/.hidden"),
                        PathBuf::from("src/vendor"),
                        PathBuf::from("src/__pycache__")
                    ],
                    &[]
                ),
                [
                    "src/.hidden/ignored.py",
                    "src/__pycache__/ignored.py",
                    "src/vendor/ignored.py"
                ]
            );
            assert_eq!(
                discover_files(
                    &[
                        PathBuf::from("src/.hidden-file"),
                        PathBuf::from("src/vendor/ignored.py")
                    ],
                    &[]
                ),
                ["src/.hidden-file", "src/vendor/ignored.py"]
            );
        });
    }

    #[test]
    fn explicit_duplicates_are_deduplicated() {
        let temp = TempDir::new("dedupe");
        temp.write("app.py", "value = 1\n");
        with_current_dir(temp.path(), || {
            assert_eq!(
                discover_files(&[PathBuf::from("app.py"), PathBuf::from("app.py")], &[]),
                ["app.py"]
            );
        });
    }

    #[cfg(unix)]
    #[test]
    fn fallback_resolves_symlinked_files_and_directories() {
        let temp = TempDir::new("symlinks");
        temp.mkdir("project");
        temp.mkdir("outside");
        temp.write("outside/target.py", "content");
        temp.write("outside/other.py", "content");
        temp.write(".hidden.py", "content");
        temp.symlink("project/file-link", Path::new("../outside/target.py"));
        temp.symlink("project/hidden-link", Path::new("../.hidden.py"));
        temp.symlink("project/broken-link", Path::new("../missing"));
        temp.symlink("project/directory-link", Path::new("../outside"));
        with_current_dir(temp.path(), || {
            assert_eq!(
                discover_files(&[PathBuf::from("project")], &[]),
                [".hidden.py", "outside/target.py"]
            );
            assert_eq!(
                discover_files(&[PathBuf::from("project/file-link")], &[]),
                ["outside/target.py"]
            );
            assert_eq!(
                discover_files(&[PathBuf::from("project/directory-link")], &[]),
                ["outside/other.py", "outside/target.py"]
            );
            assert_eq!(
                discover_files(&[PathBuf::from("project/broken-link")], &[]),
                Vec::<String>::new()
            );
        });
    }

    #[test]
    fn missing_paths_and_display_helpers_resolve_from_the_working_directory() {
        let temp = TempDir::new("missing");
        temp.write("present.py", "value = 1\n");
        with_current_dir(temp.path(), || {
            let missing = missing_paths(&[
                PathBuf::from("present.py"),
                PathBuf::from("nope.py"),
                temp.path().join("nested/missing.py"),
            ]);
            assert_eq!(missing, ["nope.py", "nested/missing.py"]);
            assert_eq!(relative_to("/repo/a.py", "/repo"), "a.py");
            assert_eq!(relative_to("/repo", "/repo"), ".");
            assert_eq!(relative_to("/other/a.py", "/repo"), "/other/a.py");
            assert_eq!(display_path(Path::new("present.py")), "present.py");
            assert_eq!(display_paths(&[PathBuf::from("present.py")]), ["present.py"]);
        });
    }

    #[test]
    fn git_listings_keep_tracked_and_untracked_files_only() {
        if !git_available() {
            return;
        }
        let temp = TempDir::new("git-discovery");
        init_repo(temp.path());
        temp.write("tracked.py", "tracked = 1\n");
        temp.write("untracked.py", "untracked = 1\n");
        temp.write("ignored.py", "ignored = 1\n");
        temp.write("node_modules/vendored.py", "vendored = 1\n");
        assert!(git(temp.path(), &["add", "tracked.py"]));
        temp.write(".gitignore", "ignored.py\n");
        with_current_dir(temp.path(), || {
            assert_eq!(
                discover_files(&[PathBuf::from(".")], &[]),
                [".gitignore", "tracked.py", "untracked.py"]
            );
            assert_eq!(
                discover_files(&[PathBuf::from(".")], &patterns(&["*.py"])),
                [".gitignore"]
            );
        });
    }

    #[test]
    fn changed_files_include_untracked_and_skip_vendored_ancestors() {
        if !git_available() {
            return;
        }
        let temp = TempDir::new("changed");
        let repo = temp.path().join("vendor/myrepo");
        temp.mkdir("vendor/myrepo");
        init_repo(&repo);
        std::fs::write(repo.join("app.py"), "value = 1\n").unwrap();
        commit_all(&repo, "init");
        std::fs::write(repo.join("app.py"), "value = 2\n").unwrap();
        std::fs::write(repo.join("new.py"), "value = 3\n").unwrap();
        temp.write("vendor/myrepo/vendor/lib.py", "x = 1\n");
        with_current_dir(&repo, || {
            assert_eq!(
                discover_changed_files(&[], &[], None),
                Some(vec!["app.py".to_string(), "new.py".to_string()])
            );
        });
    }

    #[test]
    fn changed_lines_report_ranges_and_untracked_markers() {
        if !git_available() {
            return;
        }
        let temp = TempDir::new("changed-lines");
        init_repo(temp.path());
        temp.write("app.py", "one\ntwo\nthree\n");
        commit_all(temp.path(), "init");
        temp.write("app.py", "one\nchanged\nthree\n");
        temp.write("new.py", "value = 1\n");
        with_current_dir(temp.path(), || {
            let ranges = discover_changed_lines(&[], Some("HEAD")).expect("changed lines");
            assert_eq!(ranges.get("app.py"), Some(&Some(BTreeSet::from_iter([2]))));
            assert_eq!(ranges.get("new.py"), Some(&None));
        });
    }

    #[test]
    fn unchanged_working_directory_reports_nothing() {
        if !git_available() {
            return;
        }
        let temp = TempDir::new("unchanged");
        init_repo(temp.path());
        temp.write("app.py", "value = 1\n");
        commit_all(temp.path(), "init");
        with_current_dir(temp.path(), || {
            assert_eq!(discover_changed_files(&[], &[], None), Some(Vec::new()));
            let ranges = discover_changed_lines(&[], Some("HEAD")).expect("changed lines");
            assert!(ranges.is_empty());
        });
    }
}
