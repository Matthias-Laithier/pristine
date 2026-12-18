use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use rustc_hash::FxHashSet;

use super::consts::{
    CHANGED_DIFF_OPTIONS, DEFAULT_BRANCH_FALLBACKS, DEFAULT_BRANCH_HEAD, EDITED_DIFF_OPTIONS, GIT_ENTRY,
    LINE_DIFF_OPTIONS, OCTAL_BASE,
};
use super::process::{content_edited, git_output, ls_files, repository_root};

pub fn edited_since_default_branch(root: &Path, paths: &[String]) -> Option<FxHashSet<String>> {
    if !is_complete_history(root) {
        return None;
    }
    let branch = default_branch(root)?;
    let mut arguments: Vec<&str> = vec!["diff", "--merge-base", &branch];
    arguments.extend(EDITED_DIFF_OPTIONS);
    arguments.push("--");
    arguments.extend(paths.iter().map(String::as_str));
    let output = git_output(root, &arguments)?;
    let mut edited = FxHashSet::default();
    for entry in output.split('\0').filter(|entry| !entry.is_empty()) {
        if content_edited(entry)
            && let Some(path) = entry.splitn(3, '\t').nth(2)
        {
            edited.insert(path.to_string());
        }
    }
    Some(edited)
}

pub fn ref_exists(root: &Path, reference: &str) -> bool {
    git_output(root, &["rev-parse", "--verify", "--quiet", reference]).is_some()
}

pub fn default_branch(root: &Path) -> Option<String> {
    let git_dir = root.join(GIT_ENTRY);
    let head_file = if git_dir.is_dir() {
        fs::read_to_string(git_dir.join(DEFAULT_BRANCH_HEAD)).unwrap_or_default()
    } else {
        String::new()
    };
    if let Some(reference) = head_file.trim().strip_prefix("ref: ") {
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

pub fn is_complete_history(root: &Path) -> bool {
    let git_dir = root.join(GIT_ENTRY);
    if git_dir.is_dir() && !git_dir.join("shallow").exists() {
        return true;
    }
    git_output(root, &["rev-parse", "--is-shallow-repository"]).is_some_and(|output| output.trim() == "false")
}

fn head_target(root: &Path) -> String {
    if ref_exists(root, "HEAD") {
        "HEAD".to_string()
    } else {
        "--cached".to_string()
    }
}

pub(super) fn resolve_diff_target(root: &Path, base: Option<&str>) -> Option<Vec<String>> {
    let Some(base) = base else {
        return Some(vec![head_target(root)]);
    };
    if !ref_exists(root, base) {
        return None;
    }
    let merged = git_output(root, &["merge-base", "HEAD", base]);
    Some(vec![
        merged.map_or_else(|| base.to_string(), |value| value.trim().to_string()),
    ])
}

pub fn changed_files(directory: &Path, base: Option<&str>) -> Option<Vec<PathBuf>> {
    let root = repository_root(directory)?;
    let target = resolve_diff_target(&root, base)?;
    let mut arguments: Vec<&str> = vec!["diff"];
    arguments.extend(CHANGED_DIFF_OPTIONS);
    arguments.extend(target.iter().map(String::as_str));
    arguments.push("--");
    let output = git_output(&root, &arguments)?;
    let mut names: BTreeSet<String> = output
        .split('\0')
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .collect();
    names.extend(ls_files(&root, &["--others", "--exclude-standard"])?);
    Some(
        names
            .into_iter()
            .map(|name| root.join(name))
            .filter(|path| path.is_file())
            .collect(),
    )
}

fn entry_index(files: &mut Vec<(PathBuf, FxHashSet<u32>)>, path: &Path) -> usize {
    if let Some(index) = files.iter().position(|(existing, _)| existing == path) {
        return index;
    }
    files.push((path.to_path_buf(), FxHashSet::default()));
    files.len() - 1
}

pub(super) fn record_diff_file(root: &Path, line: &str, files: &mut Vec<(PathBuf, FxHashSet<u32>)>) -> Option<usize> {
    let mut body = line.strip_prefix("+++ ").unwrap_or(line);
    body = body.trim_end_matches('\t');
    let unescaped;
    if body.len() > 1 && body.starts_with('"') && body.ends_with('"') {
        unescaped = unescape_git_path(&body[1..body.len() - 1]);
        body = &unescaped;
    }
    Some(entry_index(files, &root.join(body.strip_prefix("b/")?)))
}

pub(super) fn line_arguments(target: &[String]) -> Vec<&str> {
    let mut arguments: Vec<&str> = LINE_DIFF_OPTIONS.to_vec();
    arguments.extend(target.iter().map(String::as_str));
    arguments.push("--");
    arguments
}

pub fn unescape_git_path(quoted: &str) -> String {
    let bytes = quoted.as_bytes();
    let mut unescaped = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'\\'
            && let Some((value, next)) = escaped_at(bytes, index)
        {
            unescaped.push(value);
            index = next;
            continue;
        }
        unescaped.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&unescaped).into_owned()
}

fn escaped_at(bytes: &[u8], index: usize) -> Option<(u8, usize)> {
    let next = *bytes.get(index + 1)?;
    unescape_octal(bytes, index).or_else(|| escape_value(next).map(|value| (value, index + 2)))
}

fn unescape_octal(bytes: &[u8], index: usize) -> Option<(u8, usize)> {
    let digits = bytes.get(index + 1..index + 4)?;
    if !digits.iter().all(|digit| (b'0'..b'8').contains(digit)) {
        return None;
    }
    let value = digits
        .iter()
        .fold(0u32, |value, digit| value * OCTAL_BASE + u32::from(digit - b'0'));
    Some((value as u8, index + 4))
}

fn escape_value(byte: u8) -> Option<u8> {
    match byte {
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
    }
}
