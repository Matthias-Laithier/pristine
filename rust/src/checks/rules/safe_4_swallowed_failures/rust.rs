use tree_sitter::Node;

use super::rust_handlers::{rust_if_message, rust_match_message};
use super::rust_results::{is_exempt_ok_cleanup, rust_drop_discard, rust_let_discard};
use super::{CHECK_ID, rust_fmt};
use crate::checks::boundaries::execution_a::common;
use crate::checks::boundaries::execution_a::rust_imports::{RustResolver, call_function_node};
use crate::checks::definitions::FileVisitor;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{ParsedFile, line_of};

fn receiver_handles_error(parsed: &ParsedFile, receiver: Option<Node<'_>>) -> bool {
    let Some(call) = receiver.filter(|node| node.kind() == "call_expression") else {
        return false;
    };
    let Some(function) = call
        .child_by_field_name("function")
        .filter(|node| node.kind() == "field_expression")
    else {
        return false;
    };
    common::text(parsed, function.child_by_field_name("field")) == "inspect_err"
}

fn bare_ok_call<'tree>(parsed: &ParsedFile, statement: Node<'tree>) -> Option<(Node<'tree>, Option<Node<'tree>>)> {
    let call = statement
        .named_child(0)
        .filter(|expression| statement.named_child_count() == 1 && expression.kind() == "call_expression")?;
    let function = call.child_by_field_name("function")?;
    if function.kind() != "field_expression" || common::text(parsed, function.child_by_field_name("field")) != "ok" {
        return None;
    }
    let no_args = call
        .child_by_field_name("arguments")
        .is_some_and(|arguments| arguments.named_child_count() == 0);
    no_args.then(|| (call, function.child_by_field_name("value")))
}

fn rust_ok_drop<'a>(
    parsed: &'a ParsedFile,
    resolver: &mut Option<RustResolver<'a>>,
    fmt_imports_cache: &mut Option<bool>,
    statement: Node<'_>,
) -> Option<String> {
    let (call, receiver) = bare_ok_call(parsed, statement)?;
    if receiver_handles_error(parsed, receiver) || rust_fmt::is_infallible(parsed, receiver, fmt_imports_cache) {
        return None;
    }
    let resolver = resolver.get_or_insert_with(|| RustResolver::new(parsed));
    if is_exempt_ok_cleanup(resolver, statement, receiver) {
        return None;
    }
    Some(format!(
        "'{}' discards a Result without binding or handling it; handle the error or let it propagate",
        common::compact_node(parsed, call)
    ))
}

struct RustSwallowVisitor<'a> {
    has_err: bool,
    has_ok: bool,
    has_let: bool,
    has_drop: bool,
    resolver: Option<RustResolver<'a>>,
    fmt_imports_cache: Option<bool>,
    findings: Vec<Finding>,
}

impl<'a> RustSwallowVisitor<'a> {
    fn let_message(&mut self, parsed: &'a ParsedFile, node: Node<'_>) -> Option<String> {
        if parsed.text_of(node.child_by_field_name("pattern")) != Some("_") {
            return None;
        }
        rust_let_discard(self.resolver.get_or_insert_with(|| RustResolver::new(parsed)), node)
    }

    fn drop_message(&mut self, parsed: &'a ParsedFile, node: Node<'_>) -> Option<String> {
        if call_function_node(node).is_none_or(|func| func.kind() == "field_expression") {
            return None;
        }
        rust_drop_discard(self.resolver.get_or_insert_with(|| RustResolver::new(parsed)), node)
    }

    fn node_message(&mut self, parsed: &'a ParsedFile, node: Node<'_>) -> Option<String> {
        match node.kind() {
            "expression_statement" if self.has_ok => {
                rust_ok_drop(parsed, &mut self.resolver, &mut self.fmt_imports_cache, node)
            }
            "match_arm" if self.has_err => rust_match_message(parsed, node),
            "if_expression" if self.has_err => rust_if_message(parsed, node),
            "let_declaration" if self.has_let => self.let_message(parsed, node),
            "call_expression" if self.has_drop => self.drop_message(parsed, node),
            _ => None,
        }
    }
}

impl<'a> FileVisitor<'a> for RustSwallowVisitor<'a> {
    fn visit(&mut self, parsed: &'a ParsedFile, node: Node<'a>) {
        let Some(message) = self.node_message(parsed, node) else {
            return;
        };
        let resolver = self.resolver.get_or_insert_with(|| RustResolver::new(parsed));
        if resolver.in_test_scope(node) {
            return;
        }
        self.findings.push(common::check_finding!(
            parsed,
            line_of(node),
            Severity::Warning,
            message
        ));
    }

    fn finish(self: Box<Self>, _parsed: &'a ParsedFile, out: &mut Vec<Finding>) {
        out.extend(self.findings);
    }
}

pub(super) fn start_rust_visitor<'a>(parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    let has_err = parsed.text.contains("Err");
    let has_ok = parsed.text.contains("ok");
    let has_let = parsed.text.contains("let") && parsed.text.contains('_');
    let has_drop = parsed.text.contains("drop");
    if !(has_err || has_ok || has_let || has_drop) {
        return None;
    }
    Some(Box::new(RustSwallowVisitor {
        has_err,
        has_ok,
        has_let,
        has_drop,
        resolver: None,
        fmt_imports_cache: None,
        findings: Vec::new(),
    }))
}
