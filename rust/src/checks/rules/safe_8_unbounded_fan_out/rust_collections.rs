use tree_sitter::Node;

use super::RUST_DYNAMIC_MARKERS;
use crate::checks::boundaries::execution_a::common;
use crate::syntax::ParsedFile;

const RAYON_MARKERS: &[&str] = &["par_iter", "into_par_iter"];
const WRAPPERS: &[&str] = &["reference_expression", "parenthesized_expression", "await_expression"];

fn unwrap(mut node: Node<'_>) -> Node<'_> {
    while WRAPPERS.contains(&node.kind()) {
        let Some(inner) = (node.named_child_count() > 0).then(|| node.named_child(0)).flatten() else {
            break;
        };
        node = inner;
    }
    node
}

fn integer(parsed: &ParsedFile, node: Node<'_>) -> Option<u64> {
    if node.kind() != "integer_literal" {
        return None;
    }
    parsed.node_text(node).replace('_', "").parse().ok()
}

fn small_range(parsed: &ParsedFile, node: Node<'_>) -> bool {
    let text = common::compact(parsed, Some(node));
    if text.ends_with("..") {
        return false;
    }
    let count = node.named_child_count();
    let start = (count > 0)
        .then(|| node.named_child(0))
        .flatten()
        .and_then(|v| integer(parsed, v));
    let end = (count > 0)
        .then(|| u32::try_from(count - 1).ok().and_then(|idx| node.named_child(idx)))
        .flatten()
        .and_then(|v| integer(parsed, v));
    match (start, end) {
        (Some(start), Some(end)) => end.saturating_sub(start) <= 4,
        (None, Some(end)) if text.starts_with("..") => end <= 4,
        _ => false,
    }
}

fn fixed_collection(parsed: &ParsedFile, node: Node<'_>) -> bool {
    match node.kind() {
        "tuple_expression" => true,
        "array_expression" => node.named_child_count() <= 4,
        "range_expression" => small_range(parsed, node),
        "macro_invocation" => {
            common::compact(parsed, node.child_by_field_name("macro")).ends_with("vec")
                && (node.named_child_count() > 0)
                && node
                    .named_child(0)
                    .is_some_and(|tokens| tokens.named_child_count() <= 4)
        }
        _ => false,
    }
}

pub(super) fn dynamic_collection(parsed: &ParsedFile, node: Node<'_>) -> bool {
    let node = unwrap(node);
    let text = common::compact(parsed, Some(node));
    if RAYON_MARKERS.iter().any(|marker| text.contains(marker)) || fixed_collection(parsed, node) {
        return false;
    }
    match node.kind() {
        "identifier" | "field_expression" | "array_expression" | "range_expression" => true,
        "call_expression" | "macro_invocation" | "binary_expression" | "let_condition" | "let_chain" => {
            RUST_DYNAMIC_MARKERS.iter().any(|marker| text.contains(marker))
        }
        _ => false,
    }
}
