//! Git-backed repository queries.
//!
//! Port of `pristine/services/git.py`. Commands run with a hard timeout, a
//! missing or failing git binary is reported as `None` (never as an empty
//! repository), and `ls-files` results can be cached for the duration of a
//! scan.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use regex::Regex;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::files::git_index::{
    Configuration, Repository, XDG_IGNORE_FILE, expand_home, is_nested_repository, xdg_config_home,
};
use crate::files::ignore_rules::{IGNORE_FILE, Layer, ancestor_layers, is_ignored};
use crate::files::paths::realpath;

pub const GIT_TIMEOUT_SECONDS: u64 = 30;
pub const GIT_ENTRY: &str = ".git";
pub const UNIGNORED_FILES: [&str; 3] = ["--cached", "--others", "--exclude-standard"];
pub const DEFAULT_BRANCH_HEAD: &str = "refs/remotes/origin/HEAD";
pub const DEFAULT_BRANCH_FALLBACKS: [&str; 2] = ["refs/remotes/origin/main", "refs/remotes/origin/master"];
pub const UNCHANGED_LINE_COUNTS: (&str, &str) = ("0", "0");
pub const CACHED_OPTION: &str = "--cached";
pub const OTHERS_OPTION: &str = "--others";
pub const EXCLUDE_STANDARD_OPTION: &str = "--exclude-standard";
pub const DIRECTORY_SEPARATOR: char = '/';
pub const MAX_ENTRY_NAME_BYTES: usize = 255;

/// Variables that change how git resolves the repository, index, or config.
pub const NATIVE_UNSUPPORTED_VARIABLES: [&str; 12] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
    "GIT_OBJECT_DIRECTORY",
    "GIT_CEILING_DIRECTORIES",
    "GIT_NAMESPACE",
    "GIT_CONFIG",
    "GIT_CONFIG_GLOBAL",
    "GIT_CONFIG_SYSTEM",
    "GIT_CONFIG_NOSYSTEM",
    "GIT_CONFIG_COUNT",
];

/// Characters that make a pathspec something other than a plain prefix.
pub const NATIVE_PATHSPEC_MAGIC: [char; 6] = ['*', '?', '[', '\\', ':', '!'];

pub const EDITED_DIFF_OPTIONS: [&str; 7] = [
    "--numstat",
    "-z",
    "--no-renames",
    "--no-textconv",
    "--ignore-all-space",
    "--ignore-blank-lines",
    "--diff-filter=M",
];

pub const CHANGED_DIFF_OPTIONS: [&str; 3] = ["--name-only", "-z", "--diff-filter=ACMR"];

pub const LINE_DIFF_OPTIONS: [&str; 9] = [
    "-c",
    "core.quotePath=false",
    "diff",
    "-U0",
    "--no-color",
    "--no-ext-diff",
    "--src-prefix=a/",
    "--dst-prefix=b/",
    "--diff-filter=ACMR",
];

pub static HUNK_HEADER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^@@ -\d+(?:,(?P<old>\d+))? \+(?P<start>\d+)(?:,(?P<new>\d+))? @@").expect("hunk header pattern")
});

pub const OCTAL_BASE: u32 = 8;

type LsFilesKey = (PathBuf, Vec<String>, Vec<String>);

thread_local! {
    static LS_FILES_CACHE: RefCell<Option<FxHashMap<LsFilesKey, Option<Vec<String>>>>> =
        const { RefCell::new(None) };
}

/// Restores the previous `ls-files` cache on drop.
pub struct LsFilesCacheGuard {
    previous: Option<FxHashMap<LsFilesKey, Option<Vec<String>>>>,
}

impl Drop for LsFilesCacheGuard {
    fn drop(&mut self) {
        let previous = self.previous.take();
        LS_FILES_CACHE.with(|cell| *cell.borrow_mut() = previous);
    }
}

/// Caches `ls-files` results for the duration of the guard (`cache_ls_files`).
pub fn cache_ls_files() -> LsFilesCacheGuard {
    let previous = LS_FILES_CACHE.with(|cell| cell.borrow_mut().replace(FxHashMap::default()));
    LsFilesCacheGuard { previous }
}

/// Runs git and returns stdout on success, `None` on any failure or timeout.
pub fn git_output(directory: &Path, arguments: &[&str]) -> Option<String> {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(directory)
        .args(arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = command.spawn().ok()?;
    let mut stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut buffer = Vec::new();
        let _ = stdout.read_to_end(&mut buffer);
        buffer
    });
    let deadline = Instant::now() + Duration::from_secs(GIT_TIMEOUT_SECONDS);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {}
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = reader.join();
                return None;
            }
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            let _ = reader.join();
            return None;
        }
        std::thread::sleep(Duration::from_millis(1));
    };
    let output = reader.join().ok()?;
    if !status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&output).into_owned())
}

fn ls_files_cached(directory: &Path, options: &[&str], paths: &[String]) -> Option<Vec<String>> {
    let key = LS_FILES_CACHE.with(|cell| {
        cell.borrow().as_ref().map(|_| {
            (
                PathBuf::from(realpath(&directory.to_string_lossy())),
                options.iter().map(|option| (*option).to_string()).collect(),
                paths.to_vec(),
            )
        })
    });
    if let Some(key) = key.as_ref() {
        let cached = LS_FILES_CACHE.with(|cell| cell.borrow().as_ref().and_then(|cache| cache.get(key).cloned()));
        if let Some(cached) = cached {
            return cached;
        }
    }
    let result = native_ls_files(directory, options, paths).or_else(|| spawned_ls_files(directory, options, paths));
    if let Some(key) = key {
        LS_FILES_CACHE.with(|cell| {
            if let Some(cache) = cell.borrow_mut().as_mut() {
                cache.insert(key, result.clone());
            }
        });
    }
    result
}

fn spawned_ls_files(directory: &Path, options: &[&str], paths: &[String]) -> Option<Vec<String>> {
    let mut arguments: Vec<&str> = vec!["ls-files"];
    arguments.extend(options);
    arguments.push("-z");
    if !paths.is_empty() {
        arguments.push("--");
        arguments.extend(paths.iter().map(String::as_str));
    }
    git_output(directory, &arguments).map(|output| {
        output
            .split('\0')
            .filter(|name| !name.is_empty())
            .map(str::to_string)
            .collect()
    })
}

/// The option combinations [`native_ls_files`] reproduces exactly.
fn native_option_kinds(options: &[&str]) -> Option<(bool, bool)> {
    let mut cached = false;
    let mut untracked = false;
    let mut exclude_standard = false;
    for option in options {
        match *option {
            CACHED_OPTION => cached = true,
            OTHERS_OPTION => untracked = true,
            EXCLUDE_STANDARD_OPTION => exclude_standard = true,
            _ => return None,
        }
    }
    if (untracked && !exclude_standard) || (!cached && !untracked) {
        return None;
    }
    Some((cached, untracked))
}

/// Plain pathspecs, normalized; `None` for anything with glob or magic syntax.
fn native_targets(paths: &[String]) -> Option<Vec<String>> {
    let mut targets: Vec<String> = Vec::with_capacity(paths.len());
    for path in paths {
        if path.is_empty() || path.starts_with(DIRECTORY_SEPARATOR) || path.contains(NATIVE_PATHSPEC_MAGIC) {
            return None;
        }
        let trimmed = path.trim_end_matches(DIRECTORY_SEPARATOR);
        if trimmed.is_empty() || trimmed == "." {
            continue;
        }
        if trimmed
            .split(DIRECTORY_SEPARATOR)
            .any(|part| part.is_empty() || part == "." || part == "..")
        {
            return None;
        }
        targets.push(trimmed.to_string());
    }
    Some(targets)
}

/// `directory` relative to `worktree` as a slash-joined path.
fn native_prefix(directory: &Path, worktree: &Path) -> Option<String> {
    let relative = directory.strip_prefix(worktree).ok()?;
    let mut prefix = String::new();
    for component in relative.components() {
        let Component::Normal(name) = component else {
            return None;
        };
        if !prefix.is_empty() {
            prefix.push(DIRECTORY_SEPARATOR);
        }
        prefix.push_str(name.to_str()?);
    }
    Some(prefix)
}

/// `name` without the leading `prefix/`, or `None` when it is outside it.
fn without_prefix<'a>(name: &'a str, prefix: &str) -> Option<&'a str> {
    if prefix.is_empty() {
        return Some(name);
    }
    name.strip_prefix(prefix)?.strip_prefix(DIRECTORY_SEPARATOR)
}

fn native_selected(relative: &str, targets: &[String]) -> bool {
    targets.is_empty()
        || targets.iter().any(|target| {
            relative == target
                || relative
                    .strip_prefix(target.as_str())
                    .is_some_and(|rest| rest.starts_with(DIRECTORY_SEPARATOR))
        })
}

fn native_environment_supported() -> bool {
    NATIVE_UNSUPPORTED_VARIABLES
        .iter()
        .all(|name| std::env::var_os(name).is_none())
}

/// Reproduces `git ls-files [--cached] [--others --exclude-standard] -z`.
///
/// Reading the index and applying the ignore rules in-process avoids a process
/// spawn per listing. Returns `None` for any request or repository that is not
/// modelled exactly, so the caller falls back to the git binary.
fn native_ls_files(directory: &Path, options: &[&str], paths: &[String]) -> Option<Vec<String>> {
    let (cached, untracked) = native_option_kinds(options)?;
    let targets = native_targets(paths)?;
    if !native_environment_supported() {
        return None;
    }
    let directory = PathBuf::from(realpath(&directory.to_string_lossy()));
    let repository = Repository::discover(&directory)?;
    let configuration = Configuration::load(repository.git_dir());
    if configuration.is_bare()
        || configuration.value("core", "worktree").is_some()
        || configuration.has_foreign_object_format()
    {
        return None;
    }
    let prefix = native_prefix(&directory, repository.worktree())?;
    let indexed = repository.index_paths()?;
    let mut names: Vec<String> = Vec::new();
    if untracked {
        names.extend(native_untracked(
            &repository,
            &configuration,
            &indexed,
            &prefix,
            &targets,
        ));
    }
    if cached {
        for name in &indexed {
            let Some(relative) = without_prefix(name, &prefix) else {
                continue;
            };
            if native_selected(relative, &targets) {
                names.push(relative.to_string());
            }
        }
    }
    Some(names)
}

fn native_untracked(
    repository: &Repository,
    configuration: &Configuration,
    indexed: &[String],
    prefix: &str,
    targets: &[String],
) -> Vec<String> {
    let indexed_names: FxHashSet<&str> = indexed.iter().map(String::as_str).collect();
    let mut walk = UntrackedWalk::new(repository.worktree(), &indexed_names);
    walk.seed(repository, configuration, prefix);
    walk.descend(prefix);
    let mut files = walk.into_files();
    files.sort_unstable();
    let mut selected: Vec<String> = Vec::new();
    for name in files {
        let Some(relative) = without_prefix(&name, prefix) else {
            continue;
        };
        if native_selected(relative, targets) {
            selected.push(relative.to_string());
        }
    }
    selected
}

/// Depth-first untracked scan that keeps the active `.gitignore` layers.
struct UntrackedWalk<'a> {
    root: &'a Path,
    indexed: &'a FxHashSet<&'a str>,
    layers: Vec<Layer>,
    files: Vec<String>,
}

impl<'a> UntrackedWalk<'a> {
    fn new(root: &'a Path, indexed: &'a FxHashSet<&'a str>) -> Self {
        Self {
            root,
            indexed,
            layers: Vec::new(),
            files: Vec::new(),
        }
    }

    fn seed(&mut self, repository: &Repository, configuration: &Configuration, prefix: &str) {
        if let Some(layer) = global_excludes_path(configuration).and_then(|path| Layer::load("", &path)) {
            self.layers.push(layer);
        }
        if let Some(layer) = Layer::load("", &repository.info_exclude_path()) {
            self.layers.push(layer);
        }
        self.layers.extend(ancestor_layers(self.root, prefix));
    }

    fn into_files(self) -> Vec<String> {
        self.files
    }

    /// Walks `relative`, reporting whether it turned out to be a nested
    /// repository (which git lists as an opaque `dir/` entry).
    fn descend(&mut self, relative: &str) -> bool {
        let directory = match relative.is_empty() {
            true => self.root.to_path_buf(),
            false => self.root.join(relative),
        };
        let Ok(entries) = fs::read_dir(&directory) else {
            return false;
        };
        let mut children: Vec<(String, bool)> = Vec::new();
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if !kind.is_dir() && !kind.is_file() && !kind.is_symlink() {
                continue;
            }
            children.push((entry.file_name().to_string_lossy().into_owned(), kind.is_dir()));
        }
        if !relative.is_empty()
            && children.iter().any(|(name, _)| name == GIT_ENTRY)
            && is_nested_repository(&directory)
        {
            return true;
        }
        let pushed = children.iter().any(|(name, _)| name == IGNORE_FILE)
            && Layer::load(relative, &directory.join(IGNORE_FILE))
                .map(|layer| self.layers.push(layer))
                .is_some();
        let mut child = String::with_capacity(relative.len() + MAX_ENTRY_NAME_BYTES);
        for (name, is_directory) in children {
            if name == GIT_ENTRY {
                continue;
            }
            child.clear();
            if !relative.is_empty() {
                child.push_str(relative);
                child.push(DIRECTORY_SEPARATOR);
            }
            child.push_str(&name);
            if is_ignored(&self.layers, &child, is_directory) {
                continue;
            }
            if !is_directory {
                if !self.indexed.contains(child.as_str()) {
                    self.files.push(child.clone());
                }
                continue;
            }
            if self.descend(&child) && !self.indexed.contains(child.as_str()) {
                self.files.push(child.clone());
                self.files.last_mut().expect("just pushed").push(DIRECTORY_SEPARATOR);
            }
        }
        if pushed {
            self.layers.pop();
        }
        false
    }
}

/// `core.excludesFile`, or git's default global ignore file.
fn global_excludes_path(configuration: &Configuration) -> Option<PathBuf> {
    match configuration.value("core", "excludesfile") {
        Some(value) if !value.is_empty() => Some(expand_home(value)),
        Some(_) => None,
        None => xdg_config_home().map(|home| home.join(XDG_IGNORE_FILE)),
    }
}

/// `git ls-files <options> -z`.
pub fn ls_files(directory: &Path, options: &[&str]) -> Option<Vec<String>> {
    ls_files_cached(directory, options, &[])
}

/// `git ls-files <options> -z -- <paths>`.
pub fn ls_files_with_paths(directory: &Path, options: &[&str], paths: &[String]) -> Option<Vec<String>> {
    ls_files_cached(directory, options, paths)
}

/// `git.tracked_files`.
pub fn tracked_files(directory: &Path) -> Option<FxHashSet<String>> {
    ls_files(directory, &["--cached"]).map(|names| names.into_iter().collect())
}

/// `git.repository_root`.
pub fn repository_root(directory: &Path) -> Option<PathBuf> {
    let resolved = PathBuf::from(realpath(&directory.to_string_lossy()));
    let anchor = if resolved.is_dir() {
        resolved
    } else {
        resolved.parent()?.to_path_buf()
    };
    let mut current: Option<&Path> = Some(anchor.as_path());
    while let Some(folder) = current {
        if folder.join(GIT_ENTRY).exists() {
            return Some(folder.to_path_buf());
        }
        current = folder.parent();
    }
    None
}

/// `git.ref_exists`.
pub fn ref_exists(root: &Path, reference: &str) -> bool {
    git_output(root, &["rev-parse", "--verify", "--quiet", reference]).is_some()
}

/// `git.default_branch`.
pub fn default_branch(root: &Path) -> Option<String> {
    let git_dir = root.join(GIT_ENTRY);
    let mut content = String::new();
    if git_dir.is_dir() {
        content = fs::read_to_string(git_dir.join(DEFAULT_BRANCH_HEAD)).unwrap_or_default();
        content = content.trim().to_string();
    }
    if let Some(reference) = content.strip_prefix("ref: ") {
        return Some(reference.trim().to_string());
    }
    if let Some(head) = git_output(root, &["symbolic-ref", "--quiet", DEFAULT_BRANCH_HEAD]) {
        return Some(head.trim().to_string());
    }
    DEFAULT_BRANCH_FALLBACKS
        .into_iter()
        .find(|reference| ref_exists(root, reference))
        .map(str::to_string)
}

/// `git.content_edited`: whether a numstat entry reports added or deleted lines.
pub fn content_edited(entry: &str) -> bool {
    let mut fields = entry.splitn(3, '\t');
    match (fields.next(), fields.next()) {
        (Some(added), Some(deleted)) => (added, deleted) != UNCHANGED_LINE_COUNTS,
        _ => false,
    }
}

/// `git.is_complete_history`.
pub fn is_complete_history(root: &Path) -> bool {
    let git_dir = root.join(GIT_ENTRY);
    if git_dir.is_dir() && !git_dir.join("shallow").exists() {
        return true;
    }
    git_output(root, &["rev-parse", "--is-shallow-repository"]).is_some_and(|output| output.trim() == "false")
}

/// `git.edited_since_default_branch`.
pub fn edited_since_default_branch(root: &Path, paths: &[String]) -> Option<FxHashSet<String>> {
    let branch = if is_complete_history(root) {
        default_branch(root)
    } else {
        None
    };
    let branch = branch?;
    let mut arguments: Vec<&str> = vec!["diff", "--merge-base", &branch];
    arguments.extend(EDITED_DIFF_OPTIONS);
    arguments.push("--");
    arguments.extend(paths.iter().map(String::as_str));
    let output = git_output(root, &arguments)?;
    let mut edited = FxHashSet::default();
    for entry in output.split('\0').filter(|entry| !entry.is_empty()) {
        if content_edited(entry) {
            if let Some(path) = entry.splitn(3, '\t').nth(2) {
                edited.insert(path.to_string());
            }
        }
    }
    Some(edited)
}

fn resolve_diff_target(root: &Path, base: Option<&str>) -> Option<Vec<String>> {
    if let Some(base) = base {
        if !ref_exists(root, base) {
            return None;
        }
        let merged = git_output(root, &["merge-base", "HEAD", base]);
        return Some(vec![
            merged.map_or_else(|| base.to_string(), |value| value.trim().to_string()),
        ]);
    }
    Some(vec![if ref_exists(root, "HEAD") {
        "HEAD".to_string()
    } else {
        "--cached".to_string()
    }])
}

fn diff_names(root: &Path, base: Option<&str>) -> Option<Vec<String>> {
    let target = resolve_diff_target(root, base)?;
    let mut arguments: Vec<&str> = vec!["diff"];
    arguments.extend(CHANGED_DIFF_OPTIONS);
    arguments.extend(target.iter().map(String::as_str));
    arguments.push("--");
    let output = git_output(root, &arguments)?;
    Some(
        output
            .split('\0')
            .filter(|name| !name.is_empty())
            .map(str::to_string)
            .collect(),
    )
}

/// `git.changed_files`: tracked modifications plus untracked files.
pub fn changed_files(directory: &Path, base: Option<&str>) -> Option<Vec<PathBuf>> {
    let root = repository_root(directory)?;
    let diffed = diff_names(&root, base)?;
    let untracked = ls_files(&root, &["--others", "--exclude-standard"])?;
    let mut names: BTreeSet<String> = diffed.into_iter().collect();
    names.extend(untracked);
    Some(
        names
            .into_iter()
            .map(|name| root.join(name))
            .filter(|path| path.is_file())
            .collect(),
    )
}

/// Unescapes a git-quoted path (octal escapes and the short C escapes).
pub fn unescape_git_path(quoted: &str) -> String {
    let bytes = quoted.as_bytes();
    let mut unescaped = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'\\' && index + 1 < bytes.len() {
            let next = bytes[index + 1];
            if next.is_ascii_digit()
                && index + 3 < bytes.len()
                && bytes[index + 2].is_ascii_digit()
                && bytes[index + 3].is_ascii_digit()
                && (next as char) < '8'
                && (bytes[index + 2] as char) < '8'
                && (bytes[index + 3] as char) < '8'
            {
                let value = u32::from(next - b'0') * OCTAL_BASE * OCTAL_BASE
                    + u32::from(bytes[index + 2] - b'0') * OCTAL_BASE
                    + u32::from(bytes[index + 3] - b'0');
                unescaped.push(value as u8);
                index += 4;
                continue;
            }
            let escaped = match next {
                b'a' => Some(0x07),
                b'b' => Some(0x08),
                b'f' => Some(0x0c),
                b'n' => Some(0x0a),
                b'r' => Some(0x0d),
                b't' => Some(0x09),
                b'v' => Some(0x0b),
                b'\\' => Some(b'\\'),
                b'"' => Some(b'"'),
                _ => None,
            };
            if let Some(value) = escaped {
                unescaped.push(value);
                index += 2;
                continue;
            }
        }
        unescaped.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&unescaped).into_owned()
}

fn ranges_entry<'a>(lines_by_file: &'a mut Vec<(PathBuf, FxHashSet<u32>)>, path: &Path) -> &'a mut FxHashSet<u32> {
    if let Some(index) = lines_by_file.iter().position(|(existing, _)| existing == path) {
        return &mut lines_by_file[index].1;
    }
    lines_by_file.push((path.to_path_buf(), FxHashSet::default()));
    &mut lines_by_file.last_mut().expect("just pushed").1
}

fn record_diff_file(root: &Path, line: &str, lines_by_file: &mut Vec<(PathBuf, FxHashSet<u32>)>) -> Option<PathBuf> {
    let mut body = line.strip_prefix("+++ ").unwrap_or(line);
    body = body.trim_end_matches('\t');
    let unescaped;
    if body.len() > 1 && body.starts_with('"') && body.ends_with('"') {
        unescaped = unescape_git_path(&body[1..body.len() - 1]);
        body = &unescaped;
    }
    let relative = body.strip_prefix("b/")?;
    let target = root.join(relative);
    ranges_entry(lines_by_file, &target);
    Some(target)
}

fn record_hunk(captures: &regex::Captures<'_>, lines: &mut FxHashSet<u32>) -> (i64, i64) {
    let old_count = captures
        .name("old")
        .map_or(1, |value| value.as_str().parse().unwrap_or(1));
    let start: u32 = captures["start"].parse().unwrap_or(0);
    let new_count: u32 = captures
        .name("new")
        .map_or(1, |value| value.as_str().parse().unwrap_or(1));
    lines.extend(start..start.saturating_add(new_count));
    (old_count, i64::from(new_count))
}

/// Parses `git diff -U0` output into the changed lines of each file.
///
/// Entries keep the order in which files first appear in the patch, matching
/// the insertion order of the Python dict this ports.
pub fn parse_unified_hunks(root: &Path, patch: &str) -> Vec<(PathBuf, FxHashSet<u32>)> {
    let mut lines_by_file: Vec<(PathBuf, FxHashSet<u32>)> = Vec::new();
    let mut current: Option<PathBuf> = None;
    let mut in_header = true;
    let mut old_remaining = 0i64;
    let mut new_remaining = 0i64;
    for line in patch.lines() {
        if line.starts_with("diff --git ") {
            current = None;
            in_header = true;
            old_remaining = 0;
            new_remaining = 0;
        } else if in_header && line.starts_with("+++ ") {
            current = record_diff_file(root, line, &mut lines_by_file);
        } else if let Some(path) = current.as_ref() {
            if let Some(captures) = HUNK_HEADER.captures(line) {
                let lines = ranges_entry(&mut lines_by_file, path);
                (old_remaining, new_remaining) = record_hunk(&captures, lines);
                in_header = old_remaining == 0 && new_remaining == 0;
            } else if !in_header {
                if line.starts_with('-') || line.starts_with(' ') {
                    old_remaining -= 1;
                }
                if line.starts_with('+') || line.starts_with(' ') {
                    new_remaining -= 1;
                }
                in_header = old_remaining <= 0 && new_remaining <= 0;
            }
        } else if !in_header {
            if line.starts_with('-') || line.starts_with(' ') {
                old_remaining -= 1;
            }
            if line.starts_with('+') || line.starts_with(' ') {
                new_remaining -= 1;
            }
            in_header = old_remaining <= 0 && new_remaining <= 0;
        }
    }
    lines_by_file
}

/// Convenience map view of [`parse_unified_hunks`].
pub fn parse_unified_hunks_map(root: &Path, patch: &str) -> FxHashMap<PathBuf, FxHashSet<u32>> {
    parse_unified_hunks(root, patch).into_iter().collect()
}

/// `git.changed_line_ranges`: changed lines per file, `None` for untracked
/// files (all lines are new).
pub fn changed_line_ranges(directory: &Path, base: Option<&str>) -> Option<Vec<(PathBuf, Option<FxHashSet<u32>>)>> {
    let root = repository_root(directory)?;
    let target = resolve_diff_target(&root, base)?;
    let mut arguments: Vec<&str> = Vec::new();
    arguments.extend(LINE_DIFF_OPTIONS);
    arguments.extend(target.iter().map(String::as_str));
    arguments.push("--");
    let patch = git_output(&root, &arguments)?;
    let untracked = ls_files(&root, &["--others", "--exclude-standard"])?;
    let mut ranges: Vec<(PathBuf, Option<FxHashSet<u32>>)> = parse_unified_hunks(&root, &patch)
        .into_iter()
        .map(|(path, lines)| (path, Some(lines)))
        .collect();
    for name in untracked {
        let file = root.join(name);
        if !file.is_file() {
            continue;
        }
        match ranges.iter().position(|(existing, _)| *existing == file) {
            Some(index) => ranges[index].1 = None,
            None => ranges.push((file, None)),
        }
    }
    Some(ranges)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::test_support::{TempDir, commit_all, git, git_available, init_repo};

    /// Compares the in-process listing against the git binary for every option
    /// combination discovery uses, from the root and from subdirectories.
    fn assert_matches_git(directory: &Path) {
        let empty: Vec<String> = Vec::new();
        for options in [
            UNIGNORED_FILES.as_slice(),
            &["--cached"],
            &["--others", "--exclude-standard"],
        ] {
            for paths in [
                empty.clone(),
                vec!["sub".to_string()],
                vec!["sub/nested.py".to_string()],
            ] {
                let spawned = spawned_ls_files(directory, options, &paths).expect("git ls-files");
                let native = native_ls_files(directory, options, &paths).expect("native ls-files");
                assert_eq!(
                    native,
                    spawned,
                    "options {options:?} paths {paths:?} in {}",
                    directory.display()
                );
            }
        }
    }

    #[test]
    fn native_listing_matches_git_for_ignore_rules_and_nested_content() {
        if !git_available() {
            return;
        }
        let temp = TempDir::new("native-listing");
        init_repo(temp.path());
        temp.write(
            ".gitignore",
            concat!(
                "# comment\n",
                "*.log\n",
                "!keep.log\n",
                "/root-only.py\n",
                "anchored/path.py\n",
                "ignored_dir/\n",
                "**/deep.py\n",
                "wild*/x.py\n",
                "trailing   \n",
                "escaped\\ file.py\n"
            ),
        );
        temp.write("sub/.gitignore", "nested.py\n!keep_nested.py\n");
        for name in [
            "tracked.py",
            "sub/dropped.log",
            "sub/keep.log",
            "sub/nested.py",
            "sub/keep_nested.py",
            "sub/tracked.py",
            "sub/deep.py",
            "anchored/path.py",
            "anchored/other.py",
            "ignored_dir/hidden.py",
            "wildcard/x.py",
            "wild/x.py",
            "root-only.py",
            "sub/root-only.py",
            "trailing",
            "escaped file.py",
            "keep.log",
            "sub/other.log",
            ".hidden",
            ".hidden_dir/inside.py",
            "spaced name.py",
        ] {
            temp.write(name, "value = 1\n");
        }
        temp.mkdir("sub/empty");
        temp.mkdir("untracked_dir");
        temp.write("untracked_dir/file.py", "value = 1\n");
        temp.mkdir("nested-repo/.git/objects");
        temp.mkdir("nested-repo/.git/refs");
        temp.write("nested-repo/.git/HEAD", "ref: refs/heads/main\n");
        temp.write("nested-repo/ignored.py", "value = 1\n");
        assert!(git(
            temp.path(),
            &[
                "add",
                "-f",
                ".gitignore",
                "tracked.py",
                "sub/tracked.py",
                "sub/dropped.log"
            ]
        ));
        temp.write("deleted.py", "value = 1\n");
        assert!(git(temp.path(), &["add", "deleted.py"]));
        std::fs::remove_file(temp.path().join("deleted.py")).unwrap();

        assert_matches_git(temp.path());
        assert_matches_git(&temp.path().join("sub"));
        for options in [UNIGNORED_FILES.as_slice()] {
            let names = native_ls_files(temp.path(), options, &[]).expect("native");
            assert!(names.contains(&"keep.log".to_string()));
            assert!(names.contains(&"sub/keep_nested.py".to_string()));
            assert!(names.contains(&".hidden".to_string()));
            assert!(
                names.contains(&"sub/dropped.log".to_string()),
                "tracked files stay listed even when ignored"
            );
            assert!(!names.contains(&"sub/other.log".to_string()));
            assert!(!names.contains(&"trailing".to_string()));
            assert!(!names.contains(&"ignored_dir/hidden.py".to_string()));
            assert!(!names.contains(&"nested-repo/ignored.py".to_string()));
            assert!(names.contains(&"nested-repo/".to_string()));
            assert!(
                names.contains(&"deleted.py".to_string()),
                "index entries stay listed; discovery drops missing files later"
            );
        }
    }

    #[test]
    fn native_listing_matches_git_for_scoped_directories_and_pathspecs() {
        if !git_available() {
            return;
        }
        let temp = TempDir::new("native-scoped");
        init_repo(temp.path());
        temp.write(".gitignore", "*.tmp\n");
        for name in [
            "top.py",
            "src/app.py",
            "src/deep/lib.py",
            "src/scratch.tmp",
            "docs/readme.md",
        ] {
            temp.write(name, "value = 1\n");
        }
        assert!(git(temp.path(), &["add", "top.py", "src/app.py"]));

        assert_matches_git(temp.path());
        assert_matches_git(&temp.path().join("src"));
        assert_matches_git(&temp.path().join("src/deep"));

        let scoped = native_ls_files(&temp.path().join("src"), UNIGNORED_FILES.as_slice(), &[]).expect("scoped");
        assert_eq!(scoped, vec!["deep/lib.py".to_string(), "app.py".to_string()]);
        assert!(!scoped.iter().any(|name| name.contains("scratch.tmp")));

        let targeted =
            native_ls_files(temp.path(), UNIGNORED_FILES.as_slice(), &["src/deep".to_string()]).expect("targeted");
        let spawned =
            spawned_ls_files(temp.path(), UNIGNORED_FILES.as_slice(), &["src/deep".to_string()]).expect("git targeted");
        assert_eq!(targeted, spawned);
    }

    #[test]
    fn native_listing_matches_git_in_a_linked_worktree() {
        if !git_available() {
            return;
        }
        let temp = TempDir::new("native-worktree");
        init_repo(temp.path());
        temp.write(".gitignore", "*.tmp\n");
        for name in ["main.py", "src/lib.py", "src/scratch.tmp"] {
            temp.write(name, "value = 1\n");
        }
        commit_all(temp.path(), "init");
        let linked = temp.path().join("linked");
        assert!(git(
            temp.path(),
            &[
                "worktree",
                "add",
                "--quiet",
                "-b",
                "linked-branch",
                linked.to_str().unwrap()
            ]
        ));
        assert!(linked.join(GIT_ENTRY).is_file(), "linked worktrees use a .git file");
        temp.write("linked/extra.py", "value = 1\n");
        temp.write("linked/ignored.tmp", "value = 1\n");

        assert_matches_git(&linked);
        let names = native_ls_files(&linked, UNIGNORED_FILES.as_slice(), &[]).expect("native in worktree");
        assert!(names.contains(&"extra.py".to_string()));
        assert!(!names.contains(&"ignored.tmp".to_string()));
        assert!(names.contains(&"src/lib.py".to_string()));
    }

    #[test]
    fn native_listing_matches_git_with_a_configured_excludes_file() {
        if !git_available() {
            return;
        }
        let temp = TempDir::new("native-excludes");
        init_repo(temp.path());
        temp.write("custom-ignore", "*.secret\n!public.secret\n");
        assert!(git(
            temp.path(),
            &[
                "config",
                "core.excludesFile",
                temp.path().join("custom-ignore").to_str().unwrap()
            ]
        ));
        for name in ["app.py", "hidden.secret", "public.secret", "nested/other.secret"] {
            temp.write(name, "value = 1\n");
        }
        assert!(git(temp.path(), &["add", "app.py"]));
        assert_matches_git(temp.path());
        let names = native_ls_files(temp.path(), UNIGNORED_FILES.as_slice(), &[]).expect("native");
        assert!(!names.contains(&"hidden.secret".to_string()));
        assert!(names.contains(&"public.secret".to_string()));
    }

    #[test]
    fn native_listing_falls_back_outside_what_it_models() {
        let temp = TempDir::new("native-fallback");
        temp.write("app.py", "value = 1\n");
        assert!(native_ls_files(temp.path(), UNIGNORED_FILES.as_slice(), &[]).is_none());
        assert!(
            native_ls_files(temp.path(), &["--ignored"], &[]).is_none(),
            "unsupported option"
        );
        assert!(
            native_ls_files(temp.path(), &["--others"], &[]).is_none(),
            "untracked without exclude-standard"
        );
        assert!(
            native_ls_files(temp.path(), UNIGNORED_FILES.as_slice(), &["*.py".to_string()]).is_none(),
            "glob pathspec"
        );
        assert!(
            native_ls_files(temp.path(), UNIGNORED_FILES.as_slice(), &["../outside".to_string()]).is_none(),
            "escaping pathspec"
        );
    }

    #[test]
    fn unified_hunks_ignore_body_headers_and_unescape_paths() {
        let temp = TempDir::new("hunks");
        let root = temp.path();
        let patch = concat!(
            "diff --git a/real.py b/real.py\n",
            "--- a/real.py\n",
            "+++ b/real.py\n",
            "@@ -1,0 +2,2 @@\n",
            "+++ b/hijack.py\n",
            "+x = 1\n",
            "diff --git a/my file.py b/my file.py\n",
            "--- a/my file.py\t\n",
            "+++ b/my file.py\t\n",
            "@@ -1 +1 @@\n",
            "-a\n",
            "+b\n",
            "diff --git \"a/dir/\\303\\251.py\" \"b/dir/\\303\\251.py\"\n",
            "--- \"a/dir/\\303\\251.py\"\n",
            "+++ \"b/dir/\\303\\251.py\"\n",
            "@@ -0,0 +1,1 @@\n",
            "+c\n"
        );
        let parsed: FxHashMap<PathBuf, FxHashSet<u32>> = parse_unified_hunks(root, patch).into_iter().collect();
        assert!(!parsed.contains_key(&root.join("hijack.py")));
        assert_eq!(parsed[&root.join("real.py")], FxHashSet::from_iter([2, 3]));
        assert_eq!(parsed[&root.join("my file.py")], FxHashSet::from_iter([1]));
        assert_eq!(parsed[&root.join("dir/é.py")], FxHashSet::from_iter([1]));
    }

    #[test]
    fn unified_hunks_track_deletions_and_multiple_files() {
        let temp = TempDir::new("hunks-2");
        let patch = concat!(
            "diff --git a/one.py b/one.py\n",
            "--- a/one.py\n",
            "+++ b/one.py\n",
            "@@ -5,2 +5,0 @@\n",
            "-old\n",
            "-old\n",
            "@@ -10 +9 @@\n",
            "-gone\n",
            "+new\n",
            "diff --git a/two.py b/two.py\n",
            "--- a/two.py\n",
            "+++ b/two.py\n",
            "@@ -1,0 +1,3 @@\n",
            "+a\n",
            "+b\n",
            "+c\n"
        );
        let parsed: FxHashMap<PathBuf, FxHashSet<u32>> = parse_unified_hunks(temp.path(), patch).into_iter().collect();
        assert_eq!(parsed[&temp.path().join("one.py")], FxHashSet::from_iter([9]));
        assert_eq!(parsed[&temp.path().join("two.py")], FxHashSet::from_iter([1, 2, 3]));
    }

    #[test]
    fn unescape_and_numstat_helpers_match_git_output() {
        assert_eq!(unescape_git_path(r"dir/\303\251.py"), "dir/é.py");
        assert_eq!(unescape_git_path(r"a\tb"), "a\tb");
        assert_eq!(unescape_git_path(r"a\\b"), "a\\b");
        assert_eq!(unescape_git_path(r"a\qb"), r"a\qb");
        assert!(content_edited("1\t0\tapp.py"));
        assert!(content_edited("0\t2\tapp.py"));
        assert!(!content_edited("0\t0\tapp.py"));
        assert!(!content_edited("malformed"));
    }

    #[test]
    fn repository_queries_use_git_when_available() {
        if !git_available() {
            return;
        }
        let temp = TempDir::new("git-repo");
        init_repo(temp.path());
        temp.write("app.py", "value = 1\n");
        temp.mkdir("pkg");
        temp.write("pkg/mod.py", "value = 2\n");
        commit_all(temp.path(), "initial");

        assert_eq!(repository_root(temp.path()), Some(temp.path().to_path_buf()));
        let nested = temp.path().join("pkg");
        assert_eq!(repository_root(&nested), Some(temp.path().to_path_buf()));
        assert_eq!(
            repository_root(&temp.path().join("missing")),
            Some(temp.path().to_path_buf())
        );

        assert!(ref_exists(temp.path(), "HEAD"));
        assert!(!ref_exists(temp.path(), "refs/heads/missing"));
        assert!(is_complete_history(temp.path()));

        let tracked = tracked_files(temp.path()).expect("tracked files");
        assert!(tracked.contains("app.py"));
        assert!(tracked.contains("pkg/mod.py"));

        let cached = cache_ls_files();
        let first = ls_files(temp.path(), &UNIGNORED_FILES).expect("ls-files");
        let second = ls_files(temp.path(), &UNIGNORED_FILES).expect("cached ls-files");
        assert_eq!(first, second);
        let scoped = ls_files_with_paths(temp.path(), &UNIGNORED_FILES, &["pkg".to_string()]).expect("scoped ls-files");
        assert_eq!(scoped, vec!["pkg/mod.py".to_string()]);
        drop(cached);

        temp.write("untracked.py", "value = 3\n");
        let changed = changed_files(temp.path(), None).expect("changed files");
        assert_eq!(changed, vec![temp.path().join("untracked.py")]);
    }

    #[test]
    fn changed_lines_and_edited_files_track_working_tree_changes() {
        if !git_available() {
            return;
        }
        let temp = TempDir::new("git-diff");
        init_repo(temp.path());
        temp.write("app.py", "one\ntwo\nthree\n");
        commit_all(temp.path(), "initial");

        assert!(git(temp.path(), &["update-ref", "refs/remotes/origin/main", "HEAD"]));
        assert_eq!(default_branch(temp.path()).as_deref(), Some("refs/remotes/origin/main"));

        temp.write("app.py", "one\nchanged\nthree\n");
        temp.write("untracked.py", "new = 1\n");

        let ranges = changed_line_ranges(temp.path(), None).expect("ranges");
        let range = |name: &str| {
            ranges
                .iter()
                .find(|(path, _)| *path == temp.path().join(name))
                .map(|(_, lines)| lines.clone())
                .expect("range entry")
        };
        assert_eq!(range("app.py"), Some(FxHashSet::from_iter([2])));
        assert_eq!(range("untracked.py"), None);

        let edited = edited_since_default_branch(temp.path(), &[]).expect("edited");
        assert!(edited.contains("app.py"));
        assert!(!edited.contains("untracked.py"));

        assert!(changed_line_ranges(temp.path(), Some("refs/heads/missing")).is_none());
    }
}
