pub mod suite_a;
pub mod suite_b;

use tree_sitter::{Node, TreeCursor};

use crate::syntax::{ParsedFile, is_in_rust_test_scope};

fn advance_test_cursor(
    cursor: &mut TreeCursor<'_>,
    depth: &mut usize,
    test_depth: &mut Option<usize>,
    descend: bool,
) -> bool {
    if descend && cursor.goto_first_child() {
        *depth += 1;
        return true;
    }
    loop {
        if *test_depth == Some(*depth) {
            *test_depth = None;
        }
        if cursor.goto_next_sibling() {
            return true;
        }
        if !cursor.goto_parent() {
            return false;
        }
        *depth -= 1;
    }
}

pub(crate) enum RustTestRanges {
    WholeFile,
    Fallback,
    Ranges(Vec<(usize, usize)>),
}

impl RustTestRanges {
    pub(crate) fn is_empty(&self) -> bool {
        matches!(self, Self::Ranges(ranges) if ranges.is_empty())
    }
}

pub(crate) fn merge_byte_ranges(mut ranges: Vec<(usize, usize)>) -> Vec<(usize, usize)> {
    if ranges.len() <= 1 {
        return ranges;
    }
    ranges.sort_unstable();
    let mut merged: Vec<(usize, usize)> = Vec::with_capacity(ranges.len());
    for (start, end) in ranges {
        if let Some(last) = merged.last_mut()
            && start <= last.1
        {
            last.1 = last.1.max(end);
        } else {
            merged.push((start, end));
        }
    }
    merged
}

pub(crate) fn rust_test_scope_ranges(parsed: &ParsedFile, include_tests_module: bool) -> RustTestRanges {
    if parsed.is_test {
        return RustTestRanges::WholeFile;
    }
    if parsed.tree.root_node().has_error() {
        return RustTestRanges::Fallback;
    }
    let _ = is_in_rust_test_scope(parsed, parsed.tree.root_node());
    let mut ranges: Vec<(usize, usize)> = parsed
        .rust_test_scopes
        .get()
        .map(|slice| slice.iter().map(|&(start, end, _)| (start, end)).collect())
        .unwrap_or_default();
    if include_tests_module && parsed.text.contains("tests") && parsed.text.contains("mod") {
        ranges.extend_from_slice(&parsed.rust_semantics().tests_mod_ranges);
    }
    RustTestRanges::Ranges(merge_byte_ranges(ranges))
}

#[inline]
fn overlaps_any(ranges: &[(usize, usize)], start: usize, end: usize) -> bool {
    let idx = ranges.partition_point(|&(_, r_end)| r_end < start);
    ranges.get(idx).is_some_and(|&(r_start, _)| r_start <= end)
}

fn is_pruned_by_ranges(scope: &RustTestRanges, test_depth: Option<usize>, node: Node<'_>) -> bool {
    test_depth.is_none()
        && matches!(scope, RustTestRanges::Ranges(ranges) if !overlaps_any(ranges, node.start_byte(), node.end_byte()))
}

fn enter_test_scope(test_depth: &mut Option<usize>, depth: usize, in_scope: impl FnOnce() -> bool) -> bool {
    if test_depth.is_some() {
        return true;
    }
    let entered = in_scope();
    if entered {
        *test_depth = Some(depth);
    }
    entered
}

pub(crate) fn walk_rust_test_scopes<'tree>(
    parsed: &'tree ParsedFile,
    scope: &RustTestRanges,
    include_tests_module: bool,
    mut skip_subtree: impl FnMut(Node<'tree>) -> bool,
    mut visit: impl FnMut(Node<'tree>) -> bool,
) {
    let mut cursor = parsed.tree.walk();
    let mut depth = 0usize;
    let mut test_depth = matches!(scope, RustTestRanges::WholeFile).then_some(0);
    loop {
        let node = cursor.node();
        let pruned = skip_subtree(node) || is_pruned_by_ranges(scope, test_depth, node);
        let in_scope = !pruned
            && enter_test_scope(&mut test_depth, depth, || {
                is_in_rust_test_scope(parsed, node) || (include_tests_module && in_tests_module(parsed, node))
            });
        let descend = !pruned && (!in_scope || visit(node));
        if !advance_test_cursor(&mut cursor, &mut depth, &mut test_depth, descend) {
            break;
        }
    }
}

pub(crate) fn in_tests_module(parsed: &ParsedFile, node: Node<'_>) -> bool {
    if !parsed.text.contains("tests") || !parsed.text.contains("mod") {
        return false;
    }
    let ranges = &parsed.rust_semantics().tests_mod_ranges;
    if ranges.is_empty() {
        return false;
    }
    let (start, end) = (node.start_byte(), node.end_byte());
    ranges
        .iter()
        .any(|&(mod_start, mod_end)| mod_start <= start && end <= mod_end)
}

pub(crate) fn in_drop_impl(parsed: &ParsedFile, node: Node<'_>) -> bool {
    if !parsed.text.contains("Drop") {
        return false;
    }
    if parsed.total_named() > 0 && !parsed.has_kind("impl_item") {
        return false;
    }
    std::iter::successors(Some(node), |current| current.parent()).any(|current| {
        current.kind() == "impl_item"
            && parsed
                .text_of(current.child_by_field_name("trait"))
                .and_then(|name| name.rsplit("::").next())
                == Some("Drop")
    })
}
