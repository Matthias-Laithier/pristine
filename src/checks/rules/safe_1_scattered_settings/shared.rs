mod node_cache;
pub use node_cache::NodeCache;

use crate::syntax::ParsedFile;
use crate::syntax::fields::{child_by_field_id, field_ids};
use aho_corasick::AhoCorasick;
use std::sync::OnceLock;
use tree_sitter::Node;

static ENV_MARKER_AC: OnceLock<Option<AhoCorasick>> = OnceLock::new();
pub(crate) fn ancestors<'tree>(node: Node<'tree>) -> impl Iterator<Item = Node<'tree>> {
    std::iter::successors(node.parent(), |ancestor| ancestor.parent())
}
pub(crate) fn sorted_lines(lines: impl IntoIterator<Item = usize>) -> Vec<usize> {
    let mut lines: Vec<usize> = lines.into_iter().collect();
    lines.sort_unstable();
    lines.dedup();
    lines
}
fn env_marker_boundary(marker: &[u8], lowercase_before: bool, lowercase_after: bool) -> bool {
    if marker == b"env" {
        return !lowercase_before && !lowercase_after;
    }
    !lowercase_before || !lowercase_after
}
fn is_named_env_word(bytes: &[u8], start: usize, marker: &[u8]) -> bool {
    if marker == b"env" {
        return bytes[start..].starts_with(b"environ")
            || bytes[..start].ends_with(b"get")
            || bytes[..start].ends_with(b"set");
    }
    marker == b"Env" && bytes[start..].starts_with(b"Environ")
}

pub(crate) fn has_env_marker(text: &str) -> bool {
    let Some(ac) = ENV_MARKER_AC.get_or_init(|| AhoCorasick::new(["env", "Env", "ENV"]).ok()) else {
        return true;
    };
    let bytes = text.as_bytes();
    for matched in ac.find_iter(bytes) {
        let start = matched.start();
        let marker = &bytes[start..matched.end()];
        let lowercase_before = start > 0 && bytes[start - 1].is_ascii_lowercase();
        let lowercase_after = bytes.get(matched.end()).is_some_and(u8::is_ascii_lowercase);
        if env_marker_boundary(marker, lowercase_before, lowercase_after) || is_named_env_word(bytes, start, marker) {
            return true;
        }
    }
    false
}
fn child_mentions_env(parsed: &ParsedFile, child: Node<'_>, saw_named: &mut bool) -> bool {
    if !child.is_named() {
        return false;
    }
    *saw_named = true;
    has_env_marker(parsed.node_text(child))
}

fn mentions_environment_param(parsed: &ParsedFile, params: Node<'_>) -> bool {
    let mut cursor = params.walk();
    if !cursor.goto_first_child() {
        return parsed.kind_of(params) == "identifier" && has_env_marker(parsed.node_text(params));
    }
    let mut saw_named = false;
    loop {
        if child_mentions_env(parsed, cursor.node(), &mut saw_named) {
            return true;
        }
        if !cursor.goto_next_sibling() {
            break;
        }
    }
    !saw_named && parsed.kind_of(params) == "identifier" && has_env_marker(parsed.node_text(params))
}
pub(crate) fn params_mention_environment(
    parsed: &ParsedFile,
    nodes: &NodeCache<'_>,
    function_kinds: &[&'static str],
) -> bool {
    let fields = field_ids(parsed.language);
    nodes.nodes(function_kinds).any(|function| {
        child_by_field_id(function, fields.parameters)
            .or_else(|| child_by_field_id(function, fields.parameter))
            .is_some_and(|params| mentions_environment_param(parsed, params))
    })
}

pub type SkipRanges = Vec<(usize, usize)>;
pub type ExpiryRange = Option<(usize, usize)>;
pub type TimelineEntry<T> = (usize, ExpiryRange, SkipRanges, T);
pub fn is_active_entry(start: usize, expiry: ExpiryRange, skips: &[(usize, usize)], byte: usize) -> bool {
    if start > byte || expiry.is_some_and(|(_, end)| byte >= end) {
        return false;
    }
    !skips.iter().any(|(lo, hi)| *lo <= byte && byte < *hi)
}
pub fn latest_entry_before<T: Copy>(entries: &[TimelineEntry<T>], byte: usize, default: T) -> T {
    let mut best_pos: isize = -2;
    let mut value = default;
    for (start, expiry, skips, entry) in entries {
        if (*start as isize) >= best_pos && is_active_entry(*start, *expiry, skips, byte) {
            best_pos = *start as isize;
            value = *entry;
        }
    }
    value
}
pub fn cap_branch_entries<T: Copy>(
    entries: &[TimelineEntry<T>],
    branch_range: ExpiryRange,
    before_byte: usize,
) -> Vec<TimelineEntry<T>> {
    let Some((branch_start, branch_end)) = branch_range else {
        return entries.to_vec();
    };
    entries
        .iter()
        .map(|(start, expiry, skips, value)| {
            if expiry.is_none() && branch_start <= *start && *start <= before_byte && before_byte <= branch_end {
                (*start, Some((branch_start, branch_end)), skips.clone(), *value)
            } else {
                (*start, *expiry, skips.clone(), *value)
            }
        })
        .collect()
}
fn entry_active_at_end(expiry: ExpiryRange, skips: &[(usize, usize)], start_byte: usize, end_byte: usize) -> bool {
    let covers = expiry.is_none_or(|(lo, hi)| lo <= start_byte && hi >= end_byte);
    covers && !skips.iter().any(|(lo, hi)| *lo < end_byte && end_byte < *hi)
}
pub fn branch_clears_or_terminates<T: Copy + PartialEq>(
    entries: &[TimelineEntry<T>],
    branch: Option<Node<'_>>,
    cleared: T,
    terminates: fn(Option<Node<'_>>) -> bool,
) -> bool {
    branch.is_some_and(|branch| {
        terminates(Some(branch)) || branch_ends_cleared(entries, branch.start_byte(), branch.end_byte(), cleared)
    })
}

pub fn branch_ends_cleared<T: Copy + PartialEq>(
    entries: &[TimelineEntry<T>],
    start_byte: usize,
    end_byte: usize,
    cleared: T,
) -> bool {
    let mut best_start: isize = -2;
    let mut best_value: T = cleared;
    for (start, expiry, skips, value) in entries {
        if start_byte <= *start
            && *start <= end_byte
            && (*start as isize) >= best_start
            && entry_active_at_end(*expiry, skips, start_byte, end_byte)
        {
            best_start = *start as isize;
            best_value = *value;
        }
    }
    best_start >= start_byte as isize && best_value == cleared
}
