mod patterns;

use tree_sitter::Node;

use super::finding;
use crate::reports::findings::Finding;
use crate::syntax::parsing::owned_nodes;
use crate::syntax::{FUNCTION_KINDS, Language, ParsedFile};

const LOOP_KINDS: &[&str] = &["for_expression", "while_expression", "loop_expression"];
const RETRY_HINTS: &[&str] = &["sleep", "retry", "attempt", "backoff"];
const RUST_FIX: &str = "use a bounded retry utility with backoff and jitter instead of manual Err/sleep loops";

pub(super) fn may_retry(parsed: &ParsedFile) -> bool {
    parsed.language == Language::Rust
        && !parsed.is_test
        && LOOP_KINDS.iter().any(|kind| parsed.has_kind(kind))
        && RETRY_HINTS.iter().any(|hint| parsed.text.contains(hint))
}

fn loop_nodes(loop_node: Node<'_>) -> Vec<Node<'_>> {
    let mut stops = FUNCTION_KINDS.to_vec();
    stops.extend(LOOP_KINDS.iter().copied());
    stops.extend(["async_block", "mod_item", "impl_item", "trait_item"]);
    loop_node
        .child_by_field_name("body")
        .map(|body| owned_nodes(body, &stops))
        .unwrap_or_default()
}

fn has_counter_header(parsed: &ParsedFile, loop_node: Node<'_>) -> bool {
    let field = match loop_node.kind() {
        "for_expression" => "pattern",
        "while_expression" => "condition",
        _ => return false,
    };
    loop_node
        .child_by_field_name(field)
        .is_some_and(|node| patterns::has_retry_identifier(parsed, node))
}

fn has_retry_counter(parsed: &ParsedFile, loop_node: Node<'_>, nodes: &[Node<'_>]) -> bool {
    has_counter_header(parsed, loop_node) || patterns::has_counter_assignment(parsed, nodes)
}

fn is_retry_loop(parsed: &ParsedFile, loop_node: Node<'_>) -> bool {
    if patterns::in_test_scope(parsed, loop_node) {
        return false;
    }
    let nodes = loop_nodes(loop_node);
    if nodes
        .iter()
        .any(|node| patterns::is_method_call(parsed, *node, "try_wait"))
        || !patterns::has_error_branch(parsed, &nodes)
    {
        return false;
    }
    let continues = nodes.iter().any(|node| node.kind() == "continue_expression");
    let backoff = nodes.iter().any(|node| patterns::is_sleep_call(parsed, *node));
    continues && (backoff || has_retry_counter(parsed, loop_node, &nodes))
}

pub(super) fn rust_retries(parsed: &ParsedFile) -> Vec<Finding> {
    parsed
        .nodes_of(LOOP_KINDS)
        .into_iter()
        .filter(|loop_node| is_retry_loop(parsed, *loop_node))
        .map(|loop_node| finding::retry(parsed, loop_node, RUST_FIX))
        .collect()
}

#[cfg(test)]
mod tests;
