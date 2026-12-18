use tree_sitter::Node;

use super::super::common::{Finding, LOOPS_CHECK_ID, Language, ParsedFile, error, line_of, sorted, warning};
use super::super::rust_support::{callee, chain_parent, has_import, in_loop_body, in_test_scope, method, path_matches};

const PREFILTER: &[&str] = &[
    "sqlx",
    "diesel",
    "redis",
    "reqwest",
    ".fetch_one",
    ".fetch_all",
    ".fetch_optional",
    ".execute(",
    ".query_async",
];
const DB_ROOTS: &[&str] = &["sqlx", "diesel", "rusqlite", "tokio_postgres"];
const DB_METHODS: &[&str] = &["fetch_one", "fetch_all", "fetch_optional", "execute"];
const REDIS_METHODS: &[&str] = &["query_async", "hget"];
const LOOPS: &[&str] = &["for_expression", "while_expression"];

struct Context {
    db: bool,
    redis: bool,
    http: bool,
}

pub fn check_rust_loops(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.language != Language::Rust || parsed.is_test || !PREFILTER.iter().any(|token| parsed.text.contains(token))
    {
        return Vec::new();
    }
    let context = Context {
        db: has_import(parsed, DB_ROOTS),
        redis: has_import(parsed, &["redis"]),
        http: has_import(parsed, &["reqwest"]),
    };
    if !context.db && !context.redis && !context.http {
        return Vec::new();
    }
    let findings = parsed
        .nodes_of(&["call_expression", "macro_invocation"])
        .into_iter()
        .filter_map(|call| loop_finding(parsed, call, &context))
        .collect();
    sorted(findings)
}

fn sqlx_query(raw: &str) -> bool {
    raw.strip_prefix("sqlx::query")
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('_') || rest.starts_with('!'))
}

fn query_kind(parsed: &ParsedFile, call: Node<'_>, context: &Context, loop_kind: &str) -> Option<&'static str> {
    let raw = callee(parsed, call);
    let method = method(parsed, call);
    let method_name = method.as_deref();
    if context.db && sqlx_query(&raw) {
        return Some("database query");
    }
    if context.db && method_name.is_some_and(|name| DB_METHODS.contains(&name)) {
        return Some("database query");
    }
    if context.redis && path_matches(&raw, "redis::cmd") {
        return Some("Redis query");
    }
    if context.redis && method_name.is_some_and(|name| REDIS_METHODS.contains(&name)) {
        return Some("Redis query");
    }
    if context.http && loop_kind == "for_expression" && method_name == Some("send") {
        return Some("HTTP request");
    }
    None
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

fn has_query_ancestor(parsed: &ParsedFile, call: Node<'_>, context: &Context, loop_kind: &str) -> bool {
    let mut current = chain_parent(call);
    while let Some(parent) = current {
        if query_kind(parsed, parent, context, loop_kind).is_some() {
            return true;
        }
        current = chain_parent(parent);
    }
    false
}

fn loop_finding(parsed: &ParsedFile, call: Node<'_>, context: &Context) -> Option<Finding> {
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
