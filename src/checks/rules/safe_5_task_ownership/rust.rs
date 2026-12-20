use tree_sitter::Node;

use super::CHECK_ID;
use super::rust_cancel::{classify_handle_spawn, drop_handle_finding_resolved, timeout_join_handle_finding_resolved};
use super::rust_futures::{CallMatch, classify_free_call};
use crate::checks::boundaries::execution_a::common::{self, compact};
use crate::checks::boundaries::execution_a::rust_imports::{RustResolver, call_function_node, is_wildcard_let_value};
use crate::checks::definitions::FileVisitor;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{ParsedFile, line_of};

const DROPPED_SPAWN_MSG: &str = "drops the spawned handle; retain and join/await or abort it, or detach it explicitly";
const DROPPED_FUTURE_MSG: &str = "drops a known future without awaiting or spawning it; await or spawn the future";

fn is_drop_argument(resolver: &RustResolver<'_>, parent: Node<'_>) -> bool {
    parent.kind() == "arguments"
        && parent
            .parent()
            .filter(|node| node.kind() == "call_expression")
            .is_some_and(|call| resolver.is_drop_call(call))
}

fn expression_statement_discards(stmt: Node<'_>) -> bool {
    let mut cursor = stmt.walk();
    if stmt.children(&mut cursor).any(|child| child.kind() == ";") {
        return true;
    }
    std::iter::successors(stmt.next_named_sibling(), |node| node.next_named_sibling())
        .any(|sibling| !matches!(sibling.kind(), "line_comment" | "block_comment" | "doc_comment"))
}

fn is_discarded_expr(resolver: &RustResolver<'_>, mut expr: Node<'_>) -> bool {
    let parsed = resolver.parsed();
    while let Some(parent) = expr.parent() {
        match parent.kind() {
            "parenthesized_expression" => expr = parent,
            "expression_statement" => return expression_statement_discards(parent),
            "let_declaration" => return is_wildcard_let_value(parsed, expr),
            "arguments" => return is_drop_argument(resolver, parent),
            _ => return false,
        }
    }
    false
}

fn dropped_finding(parsed: &ParsedFile, call: Node<'_>, detail: &str) -> Finding {
    let callee = compact(parsed, call.child_by_field_name("function"));
    common::check_finding!(
        parsed,
        line_of(call),
        Severity::Error,
        format!("'{callee}(...)' {detail}")
    )
}

fn dropped_timeout_call(resolver: &RustResolver<'_>, call: Node<'_>) -> Option<Finding> {
    if resolver.in_test_scope(call) {
        return None;
    }
    timeout_join_handle_finding_resolved(resolver, call).or_else(|| {
        is_discarded_expr(resolver, call).then(|| dropped_finding(resolver.parsed(), call, DROPPED_FUTURE_MSG))
    })
}

fn dropped_free_call(
    resolver: &RustResolver<'_>,
    call: Node<'_>,
    function: Node<'_>,
    has_spawn: bool,
    has_drop: bool,
) -> Option<Finding> {
    let parsed = resolver.parsed();
    match resolver.match_call_function(call, function, |r| classify_free_call(r, has_spawn, has_drop))? {
        CallMatch::Drop => (!resolver.in_test_scope(call))
            .then(|| drop_handle_finding_resolved(resolver, call))
            .flatten(),
        CallMatch::Timeout => dropped_timeout_call(resolver, call),
        CallMatch::Spawn => (is_discarded_expr(resolver, call) && !resolver.in_test_scope(call))
            .then(|| dropped_finding(parsed, call, DROPPED_SPAWN_MSG)),
        CallMatch::KnownFuture => (is_discarded_expr(resolver, call) && !resolver.in_test_scope(call))
            .then(|| dropped_finding(parsed, call, DROPPED_FUTURE_MSG)),
    }
}

fn dropped_call_finding<'a>(
    parsed: &'a ParsedFile,
    resolver: &mut Option<RustResolver<'a>>,
    call: Node<'_>,
    has_spawn: bool,
    has_drop: bool,
) -> Option<Finding> {
    let function = call_function_node(call)?;
    if function.kind() != "field_expression" {
        let resolver = resolver.get_or_insert_with(|| RustResolver::new(parsed));
        return dropped_free_call(resolver, call, function, has_spawn, has_drop);
    }
    let is_spawn_method = has_spawn
        && matches!(
            parsed.text_of(function.child_by_field_name("field")),
            Some("spawn" | "spawn_blocking")
        );
    if !is_spawn_method {
        return None;
    }
    let resolver = resolver.get_or_insert_with(|| RustResolver::new(parsed));
    (is_discarded_expr(resolver, call)
        && classify_handle_spawn(resolver, function).is_some()
        && !resolver.in_test_scope(call))
    .then(|| dropped_finding(parsed, call, DROPPED_SPAWN_MSG))
}

fn dropped_async_block(resolver: &RustResolver<'_>, block: Node<'_>) -> Option<Finding> {
    (is_discarded_expr(resolver, block) && !resolver.in_test_scope(block)).then(|| {
        common::check_finding!(
            resolver.parsed(),
            line_of(block),
            Severity::Error,
            "async block is dropped without being awaited or spawned; await or spawn the future",
        )
    })
}

struct RustTaskVisitor<'a> {
    has_spawn: bool,
    has_drop: bool,
    has_calls: bool,
    has_async: bool,
    resolver: Option<RustResolver<'a>>,
    findings: Vec<Finding>,
}

impl<'a> FileVisitor<'a> for RustTaskVisitor<'a> {
    fn visit(&mut self, parsed: &'a ParsedFile, node: Node<'a>) {
        let hit = match node.kind() {
            "call_expression" if self.has_calls => {
                dropped_call_finding(parsed, &mut self.resolver, node, self.has_spawn, self.has_drop)
            }
            "async_block" if self.has_async => {
                let resolver = self.resolver.get_or_insert_with(|| RustResolver::new(parsed));
                dropped_async_block(resolver, node)
            }
            _ => None,
        };
        if let Some(finding) = hit {
            self.findings.push(finding);
        }
    }

    fn finish(mut self: Box<Self>, _parsed: &'a ParsedFile, out: &mut Vec<Finding>) {
        self.findings.sort_by_key(|finding| finding.line);
        out.extend(self.findings);
    }
}

pub(super) fn start_rust_visitor<'a>(parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    if parsed.is_test {
        return None;
    }
    let has_spawn = parsed.text.contains("spawn");
    let has_drop = has_spawn && parsed.text.contains("drop");
    let has_calls = has_spawn
        || ["tokio", "reqwest", "futures", "async_std"]
            .iter()
            .any(|t| parsed.text.contains(t));
    let has_async = parsed.text.contains("async");
    if !has_calls && !has_async {
        return None;
    }
    Some(Box::new(RustTaskVisitor {
        has_spawn,
        has_drop,
        has_calls,
        has_async,
        resolver: None,
        findings: Vec::new(),
    }))
}

#[cfg(test)]
#[path = "rust_tests.rs"]
mod tests;
