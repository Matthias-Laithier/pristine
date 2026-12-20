use std::collections::BTreeSet;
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
    let mut args = vec!["diff", "--merge-base", &branch];
    args.extend(EDITED_DIFF_OPTIONS);
    args.push("--");
    args.extend(paths.iter().map(String::as_str));
    let output = git_output(root, &args)?;
    Some(
        output
            .split('\0')
            .filter(|entry| !entry.is_empty() && content_edited(entry))
            .filter_map(|entry| entry.splitn(3, '\t').nth(2).map(str::to_string))
            .collect(),
    )
}

pub fn ref_exists(root: &Path, reference: &str) -> bool {
    git_output(root, &["rev-parse", "--verify", "--quiet", reference]).is_some()
}

fn can_read_refs_directly(git_dir: &Path) -> bool {
    git_dir.is_dir()
        && ["GIT_DIR", "GIT_COMMON_DIR"]
            .iter()
            .all(|k| std::env::var_os(k).is_none())
        && !git_dir.join("commondir").exists()
        && !git_dir.join("reftable").exists()
        && !git_dir.join("refs/reftable").exists()
}

fn read_git_file(path: &Path) -> Option<Option<String>> {
    match std::fs::read_to_string(path) {
        Ok(contents) => Some(Some(contents)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Some(None),
        Err(error) => {
            eprintln!("pristine: cannot read {}: {error}", path.display());
            None
        }
    }
}

fn packed_has_ref(packed: Option<&str>, reference: &str) -> bool {
    let Some(text) = packed else { return false };
    text.lines()
        .filter(|l| !l.starts_with(['#', '^']))
        .filter_map(|l| l.split_once(' '))
        .any(|(_, name)| name.trim_end_matches('\r') == reference)
}

fn loose_ref_exists(git_dir: &Path, reference: &str) -> Option<bool> {
    let Some(contents) = read_git_file(&git_dir.join(reference))? else {
        return Some(false);
    };
    let trimmed = contents.trim();
    (matches!(trimmed.len(), 40 | 64) && trimmed.bytes().all(|byte| byte.is_ascii_hexdigit())).then_some(true)
}

fn fast_default_branch(git_dir: &Path) -> Option<Option<String>> {
    if !can_read_refs_directly(git_dir) {
        return None;
    }
    if let Some(head) = read_git_file(&git_dir.join(DEFAULT_BRANCH_HEAD))?
        && let Some(reference) = head.trim().strip_prefix("ref: ")
    {
        return Some(Some(reference.trim().to_string()));
    }
    let packed = read_git_file(&git_dir.join("packed-refs"))?;
    for reference in DEFAULT_BRANCH_FALLBACKS {
        if loose_ref_exists(git_dir, reference)? || packed_has_ref(packed.as_deref(), reference) {
            return Some(Some(reference.to_string()));
        }
    }
    Some(None)
}

pub fn default_branch(root: &Path) -> Option<String> {
    if let Some(result) = fast_default_branch(&root.join(GIT_ENTRY)) {
        return result;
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
    (git_dir.is_dir() && !git_dir.join("shallow").exists())
        || git_output(root, &["rev-parse", "--is-shallow-repository"]).is_some_and(|out| out.trim() == "false")
}

pub(super) fn resolve_diff_target(root: &Path, base: Option<&str>) -> Option<Vec<String>> {
    let Some(base) = base else {
        let head = if ref_exists(root, "HEAD") { "HEAD" } else { "--cached" };
        return Some(vec![head.to_string()]);
    };
    ref_exists(root, base).then(|| {
        let merged = git_output(root, &["merge-base", "HEAD", base]);
        vec![merged.map_or_else(|| base.to_string(), |v| v.trim().to_string())]
    })
}

pub fn changed_files(directory: &Path, base: Option<&str>) -> Option<Vec<PathBuf>> {
    let root = repository_root(directory)?;
    let target = resolve_diff_target(&root, base)?;
    let mut args: Vec<&str> = ["diff"].into_iter().chain(CHANGED_DIFF_OPTIONS).collect();
    args.extend(target.iter().map(String::as_str).chain(["--"]));
    let output = git_output(&root, &args)?;
    let mut names: BTreeSet<String> = output.split('\0').map(str::to_string).collect();
    names.remove("");
    names.extend(ls_files(&root, &["--others", "--exclude-standard"])?);
    Some(
        names
            .into_iter()
            .filter_map(|n| Some(root.join(n)).filter(|p| p.is_file()))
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
    let mut args = LINE_DIFF_OPTIONS.to_vec();
    args.extend(target.iter().map(String::as_str));
    args.push("--");
    args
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
    digits.iter().all(|d| (b'0'..b'8').contains(d)).then(|| {
        let value = digits.iter().fold(0u32, |v, d| v * OCTAL_BASE + u32::from(d - b'0'));
        (value as u8, index + 4)
    })
}

fn escape_value(byte: u8) -> Option<u8> {
    let index = b"abfnrtv\\\"".iter().position(|&key| key == byte)?;
    Some(b"\x07\x08\x0c\x0a\x0d\x09\x0b\\\""[index])
}
