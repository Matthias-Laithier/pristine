#[cfg(test)]
mod tests;

use std::cmp::Ordering;

use tree_sitter::Node;

use crate::files::is_non_production_rust_target;
use crate::reports::findings::Finding;
use crate::syntax::ParsedFile;
pub(crate) use crate::syntax::is_in_rust_test_scope as is_in_test;

pub(crate) fn is_exempt_rust_file(parsed: &ParsedFile) -> bool {
    !parsed.language.is_rust() || parsed.is_test || is_non_production_rust_target(parsed.pure_path())
}

pub(crate) fn method_call_parts<'a>(
    parsed: &'a ParsedFile,
    call: Node<'a>,
) -> Option<(Node<'a>, &'a str, Node<'a>, Option<Node<'a>>)> {
    if call.kind() != "call_expression" {
        return None;
    }
    let arguments = call.child_by_field_name("arguments")?;
    let mut function = call.child_by_field_name("function")?;
    let mut type_args = None;
    if function.kind() == "generic_function" {
        type_args = function.child_by_field_name("type_arguments");
        function = function.child_by_field_name("function")?;
    }
    if function.kind() != "field_expression" {
        return None;
    }
    let receiver = function.child_by_field_name("value")?;
    let field = function.child_by_field_name("field")?;
    Some((receiver, parsed.node_text(field), arguments, type_args))
}

pub(crate) fn callee_path<'a>(parsed: &'a ParsedFile, call: Node<'a>) -> Option<(&'a str, Option<Node<'a>>)> {
    if call.kind() != "call_expression" {
        return None;
    }
    let mut function = call.child_by_field_name("function")?;
    let mut type_args = None;
    if function.kind() == "generic_function" {
        type_args = function.child_by_field_name("type_arguments");
        function = function.child_by_field_name("function")?;
    }
    match function.kind() {
        "identifier" | "scoped_identifier" => Some((parsed.node_text(function), type_args)),
        _ => None,
    }
}

pub(crate) fn unwrap_parens(mut node: Node<'_>) -> Node<'_> {
    while node.kind() == "parenthesized_expression" {
        let Some(inner) = node.named_child(0) else {
            break;
        };
        node = inner;
    }
    node
}

pub(crate) fn sort_and_dedup(findings: &mut Vec<Finding>) {
    findings.sort_by(compare_findings);
    findings.dedup_by(|left, right| {
        left.line == right.line && left.check_id == right.check_id && left.message == right.message
    });
}

fn compare_findings(left: &Finding, right: &Finding) -> Ordering {
    left.line
        .cmp(&right.line)
        .then_with(|| left.message.cmp(&right.message))
}
