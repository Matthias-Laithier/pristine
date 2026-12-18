use std::path::{Path, PathBuf};
use std::str::FromStr;

use rustc_hash::FxHashSet;

use super::diff::{line_arguments, record_diff_file, resolve_diff_target};
use super::process::{git_output, ls_files, repository_root};

struct Hunk {
    old_count: i64,
    start: u32,
    new_count: u32,
}

struct HunkState {
    in_header: bool,
    old_remaining: i64,
    new_remaining: i64,
}

impl Default for HunkState {
    fn default() -> Self {
        Self {
            in_header: true,
            old_remaining: 0,
            new_remaining: 0,
        }
    }
}

impl HunkState {
    fn after(hunk: &Hunk, lines: &mut FxHashSet<u32>) -> Self {
        lines.extend(hunk.start..hunk.start.saturating_add(hunk.new_count));
        Self {
            in_header: hunk.old_count == 0 && hunk.new_count == 0,
            old_remaining: hunk.old_count,
            new_remaining: i64::from(hunk.new_count),
        }
    }

    fn consume(&mut self, line: &str) {
        if line.starts_with('-') || line.starts_with(' ') {
            self.old_remaining -= 1;
        }
        if line.starts_with('+') || line.starts_with(' ') {
            self.new_remaining -= 1;
        }
        self.in_header = self.old_remaining <= 0 && self.new_remaining <= 0;
    }

    fn advance(&mut self, line: &str, files: &mut [(PathBuf, FxHashSet<u32>)], index: usize) {
        let Some(entry) = files.get_mut(index) else {
            return;
        };
        match parse_hunk_header(line) {
            Some(hunk) => *self = Self::after(&hunk, &mut entry.1),
            None if !self.in_header => self.consume(line),
            None => {}
        }
    }
}

fn split_count(part: &str) -> Option<(&str, &str)> {
    let (head, count) = part.split_once(',').unwrap_or((part, ""));
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    (digits(head) && (count.is_empty() || digits(count))).then_some((head, count))
}

fn count_or_default<T: FromStr>(count: &str, default: T) -> T {
    match count.is_empty() {
        true => default,
        false => count.parse().unwrap_or(default),
    }
}

fn parse_hunk_header(line: &str) -> Option<Hunk> {
    let rest = line.strip_prefix("@@ -")?;
    let (old_part, rest) = rest.split_once(' ')?;
    let (new_part, tail) = rest.strip_prefix('+')?.split_once(' ')?;
    if !tail.starts_with("@@") {
        return None;
    }
    let (_, old_count) = split_count(old_part)?;
    let (start, new_count) = split_count(new_part)?;
    Some(Hunk {
        old_count: count_or_default(old_count, 1),
        start: start.parse().unwrap_or(0),
        new_count: count_or_default(new_count, 1),
    })
}

pub fn parse_unified_hunks(root: &Path, patch: &str) -> Vec<(PathBuf, FxHashSet<u32>)> {
    let mut files: Vec<(PathBuf, FxHashSet<u32>)> = Vec::new();
    let mut current: Option<usize> = None;
    let mut state = HunkState::default();
    for line in patch.lines() {
        if line.starts_with("diff --git ") {
            current = None;
            state = HunkState::default();
        } else if state.in_header && line.starts_with("+++ ") {
            current = record_diff_file(root, line, &mut files);
        } else if let Some(index) = current {
            state.advance(line, &mut files, index);
        } else if !state.in_header {
            state.consume(line);
        }
    }
    files
}

pub fn parse_unified_hunks_map(root: &Path, patch: &str) -> rustc_hash::FxHashMap<PathBuf, FxHashSet<u32>> {
    parse_unified_hunks(root, patch).into_iter().collect()
}

fn mark_untracked(ranges: &mut Vec<(PathBuf, Option<FxHashSet<u32>>)>, file: PathBuf) {
    if !file.is_file() {
        return;
    }
    match ranges.iter().position(|(existing, _)| *existing == file) {
        Some(index) => ranges[index].1 = None,
        None => ranges.push((file, None)),
    }
}

pub fn changed_line_ranges(directory: &Path, base: Option<&str>) -> Option<Vec<(PathBuf, Option<FxHashSet<u32>>)>> {
    let root = repository_root(directory)?;
    let target = resolve_diff_target(&root, base)?;
    let patch = git_output(&root, &line_arguments(&target))?;
    let untracked = ls_files(&root, &["--others", "--exclude-standard"])?;
    let mut ranges: Vec<(PathBuf, Option<FxHashSet<u32>>)> = parse_unified_hunks(&root, &patch)
        .into_iter()
        .map(|(path, lines)| (path, Some(lines)))
        .collect();
    for name in untracked {
        mark_untracked(&mut ranges, root.join(name));
    }
    Some(ranges)
}
