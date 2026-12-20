mod diesel;
mod materialization;
mod queries;
mod redis;
mod sqlx_queries;
mod transactions;
mod tx_scope;

use tree_sitter::Node;

use crate::checks::boundaries::backend::common::{
    Finding, LOOPS_CHECK_ID, Language, ParsedFile, error, line_of, sorted, warning,
};
use crate::checks::boundaries::backend::rust_support::{callee, chain_parent, in_loop_body, in_test_scope};
use materialization::route_materialization_findings;
use queries::{QueryContext, prefilter_matches, query_kind};
use transactions::uncommitted_tx_findings;

const LOOPS: &[&str] = &["for_expression", "while_expression"];

pub fn check_rust_loops(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.language != Language::Rust || parsed.is_test || !prefilter_matches(parsed) {
        return Vec::new();
    }
    let context = QueryContext::from(parsed);
    if !context.has_any() {
        return Vec::new();
    }
    let mut findings: Vec<Finding> = parsed
        .nodes_of(&["call_expression", "macro_invocation"])
        .into_iter()
        .filter_map(|call| loop_finding(parsed, call, &context))
        .collect();
    if context.any_sqlx() || context.any_diesel() {
        findings.extend(route_materialization_findings(parsed, &context.scopes));
    }
    if context.any_sqlx() && parsed.text.contains(".begin(") {
        findings.extend(uncommitted_tx_findings(parsed, &context.scopes));
    }
    sorted(findings)
}

fn enclosing_loop(call: Node<'_>) -> Option<Node<'_>> {
    let mut current = call.parent();
    while let Some(node) = current {
        if matches!(node.kind(), "function_item" | "closure_expression") {
            return None;
        }
        if LOOPS.contains(&node.kind()) && in_loop_body(node, call) {
            return Some(node);
        }
        current = node.parent();
    }
    None
}

fn retry_loop(parsed: &ParsedFile, loop_node: Node<'_>) -> bool {
    let text = parsed.node_text(loop_node).to_ascii_lowercase();
    let body_offset = loop_node
        .child_by_field_name("body")
        .map(|body| body.start_byte() - loop_node.start_byte())
        .unwrap_or(text.len());
    let header = text.get(..body_offset).unwrap_or(&text);
    let markers = ["retry", "retries", "backoff", "attempt"];
    if markers.iter().any(|marker| header.contains(marker)) {
        return true;
    }
    let retry_name = markers.iter().any(|marker| text.contains(marker));
    let backoff = ["backoff", "sleep", "delay"].iter().any(|marker| text.contains(marker));
    retry_name && backoff
}

fn has_query_ancestor(parsed: &ParsedFile, call: Node<'_>, context: &QueryContext<'_>, loop_kind: &str) -> bool {
    let mut current = chain_parent(call);
    while let Some(parent) = current {
        if query_kind(parsed, parent, context, loop_kind).is_some() {
            return true;
        }
        current = chain_parent(parent);
    }
    false
}

fn loop_finding(parsed: &ParsedFile, call: Node<'_>, context: &QueryContext<'_>) -> Option<Finding> {
    let loop_node = enclosing_loop(call)?;
    let loop_kind = loop_node.kind();
    let kind = query_kind(parsed, call, context, loop_kind)?;
    if in_test_scope(parsed, call) || retry_loop(parsed, loop_node) {
        return None;
    }
    if has_query_ancestor(parsed, call, context, loop_kind) {
        return None;
    }
    let raw = callee(parsed, call);
    let message = format!("{kind} '{raw}()' runs inside a loop (N+1 query); batch the read or reuse the connection");
    let finding = if kind == "HTTP request" {
        warning(parsed, line_of(call), LOOPS_CHECK_ID, message)
    } else {
        error(parsed, line_of(call), LOOPS_CHECK_ID, message)
    };
    Some(finding)
}
