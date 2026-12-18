use tree_sitter::Node;

use crate::reports::findings::Finding;
use crate::syntax::ParsedFile;
use crate::syntax::parsing::compact_str;

use super::wildcard_finding;

const RUST_TEST_MARKER_KINDS: &[&str] = &["attribute_item", "inner_attribute_item"];
const RUST_ATTRIBUTE_TRAVERSAL_KINDS: &[&str] = &[
    "attribute_item",
    "inner_attribute_item",
    "line_comment",
    "block_comment",
    "doc_comment",
];

fn rust_is_test_marker(attribute: &str) -> bool {
    let compact: String = attribute
        .chars()
        .filter(|character| !character.is_whitespace())
        .collect();
    compact.starts_with("#[test]")
        || compact.ends_with("::test]")
        || compact.contains("::test(")
        || (compact.contains("cfg(") && compact.contains("test") && !compact.contains("not(test)"))
}

fn rust_has_test_attribute(parsed: &ParsedFile, item: Node<'_>) -> bool {
    let mut previous = item.prev_named_sibling();
    while let Some(attribute) = previous {
        let kind = attribute.kind();
        if RUST_TEST_MARKER_KINDS.contains(&kind) && rust_is_test_marker(parsed.node_text(attribute)) {
            return true;
        }
        if !RUST_ATTRIBUTE_TRAVERSAL_KINDS.contains(&kind) {
            return false;
        }
        previous = attribute.prev_named_sibling();
    }
    false
}

pub(crate) fn rust_inside_test_code(parsed: &ParsedFile, node: Node<'_>) -> bool {
    std::iter::successors(Some(node), |item| item.parent()).any(|item| rust_has_test_attribute(parsed, item))
}

fn rust_prelude_wildcard(path: &str) -> bool {
    path == "prelude::*" || path.ends_with("::prelude::*")
}

pub(super) fn rust_wildcard_imports(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.is_test {
        return Vec::new();
    }
    parsed
        .nodes_of(&["use_wildcard"])
        .into_iter()
        .filter(|node| !rust_inside_test_code(parsed, *node))
        .filter(|node| !rust_prelude_wildcard(&compact_str(parsed.node_text(*node))))
        .map(|node| wildcard_finding(parsed, node))
        .collect()
}
