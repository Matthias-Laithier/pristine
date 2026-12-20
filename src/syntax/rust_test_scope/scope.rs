use tree_sitter::Node;

use super::node_attrs::{
    INNER_ATTR_CONTAINERS, has_child_test_attribute, has_inner_test_attribute, has_preceding_test_attribute,
    is_test_macro_invocation,
};
use super::ranges::{TestScopeRange, collect_ranges};
use crate::syntax::ParsedFile;

fn matches_same_span(ranges: &[TestScopeRange], end_idx: usize, node: Node<'_>) -> bool {
    let (start, end) = (node.start_byte(), node.end_byte());
    let mut first_idx = end_idx;
    while first_idx > 0 && ranges[first_idx - 1].0 == start && ranges[first_idx - 1].1 == end {
        first_idx -= 1;
    }
    let slice = &ranges[first_idx..=end_idx];
    std::iter::successors(Some(node), |item| item.parent())
        .take_while(|item| item.start_byte() == start && item.end_byte() == end)
        .any(|item| slice.iter().any(|&(_, _, id)| id == item.id()))
}

fn contains_node(ranges: &[TestScopeRange], node: Node<'_>) -> bool {
    let idx = ranges.partition_point(|&(range_start, _, _)| range_start <= node.start_byte());
    if idx == 0 {
        return false;
    }
    let (range_start, range_end, _) = ranges[idx - 1];
    let (start, end) = (node.start_byte(), node.end_byte());
    if end > range_end {
        return false;
    }
    (start != range_start || end != range_end) || matches_same_span(ranges, idx - 1, node)
}

fn node_marks_test_scope(parsed: &ParsedFile, item: Node<'_>) -> bool {
    let kind = item.kind();
    let own_attr = if INNER_ATTR_CONTAINERS.contains(&kind) {
        has_inner_test_attribute(parsed, item)
    } else {
        has_child_test_attribute(parsed, item)
    };
    own_attr
        || (kind != "source_file"
            && (has_preceding_test_attribute(parsed, item) || is_test_macro_invocation(parsed, item)))
}

pub(crate) fn is_in_rust_test_scope_fallback(parsed: &ParsedFile, node: Node<'_>) -> bool {
    if parsed.is_test {
        return true;
    }
    std::iter::successors(Some(node), |item| item.parent()).any(|item| node_marks_test_scope(parsed, item))
}

pub fn is_in_rust_test_scope(parsed: &ParsedFile, node: Node<'_>) -> bool {
    if parsed.is_test {
        return true;
    }
    if !parsed.tree.root_node().has_error() {
        let ranges = parsed.rust_test_scopes.get_or_init(|| collect_ranges(parsed));
        return contains_node(ranges, node);
    }
    is_in_rust_test_scope_fallback(parsed, node)
}
