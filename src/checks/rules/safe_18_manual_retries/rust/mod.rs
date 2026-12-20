mod patterns;

use tree_sitter::Node;

use super::finding;
use crate::checks::definitions::FileVisitor;
use crate::reports::findings::Finding;
use crate::syntax::parsing::owned_nodes;
use crate::syntax::{FUNCTION_KINDS, Language, ParsedFile};

pub(super) const LOOP_KINDS: &[&str] = &["for_expression", "while_expression", "loop_expression"];
const RETRY_HINTS: &[&str] = &["sleep", "retry", "attempt", "backoff"];
const RUST_FIX: &str = "use a bounded retry utility with backoff and jitter instead of manual Err/sleep loops";

pub(super) fn may_retry(parsed: &ParsedFile) -> bool {
    parsed.language == Language::Rust
        && !parsed.is_test
        && parsed.text.contains("continue")
        && (parsed.text.contains("Err") || parsed.text.contains("is_err"))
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
    let text = parsed.node_text(loop_node);
    if !text.contains("continue") || (!text.contains("Err") && !text.contains("is_err")) {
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
    continues
        && (backoff || has_retry_counter(parsed, loop_node, &nodes))
        && !patterns::in_test_scope(parsed, loop_node)
}

struct RustRetryVisitor {
    findings: Vec<Finding>,
}

impl<'a> FileVisitor<'a> for RustRetryVisitor {
    fn visit(&mut self, parsed: &'a ParsedFile, node: Node<'a>) {
        if is_retry_loop(parsed, node) {
            self.findings.push(finding::retry(parsed, node, RUST_FIX));
        }
    }

    fn finish(self: Box<Self>, _parsed: &'a ParsedFile, out: &mut Vec<Finding>) {
        out.extend(self.findings);
    }
}

pub(super) fn start_rust_visitor<'a>() -> Box<dyn FileVisitor<'a> + 'a> {
    Box::new(RustRetryVisitor { findings: Vec::new() })
}

#[cfg(test)]
mod tests;
