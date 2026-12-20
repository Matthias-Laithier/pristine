use tree_sitter::Node;

use super::{CALLBACK_KINDS, CHECK_ID, constructor_name, method_name};
use crate::checks::boundaries::execution_b::common::{SCRIPT_FUNCTION_KINDS, error, unwrap_parens, warning};
use crate::reports::findings::Finding;
use crate::syntax::parsing::{line_of, owned_nodes, subtree_nodes};
use crate::syntax::{ParsedFile, named_children};

const FOREACH_MSG: &str = "forEach ignores returned promises; use for..of or bounded concurrency";
const PROMISE_MSG: &str = "async Promise executor swallows rejections; use an async function directly";
const SILENT_CATCH_MSG: &str = "silent .catch() swallows async rejections; log, handle, or propagate the error";
const BUILTIN_ERROR_CTORS: &[&str] = &[
    "Error",
    "TypeError",
    "RangeError",
    "SyntaxError",
    "ReferenceError",
    "URIError",
    "EvalError",
    "AggregateError",
];
const PASSTHROUGH_MSG: &str = "redundant catch clause only rethrows the caught error; remove the catch block";

fn has_async_keyword(target: Node<'_>) -> bool {
    (0..target.child_count()).any(|index| target.child(index).is_some_and(|child| child.kind() == "async"))
}

fn is_async_callback(node: Option<Node<'_>>) -> bool {
    let Some(node) = node else {
        return false;
    };
    let target = unwrap_parens(node);
    CALLBACK_KINDS.contains(&target.kind()) && has_async_keyword(target)
}

fn first_arg(node: Node<'_>) -> Option<Node<'_>> {
    let arguments = node.child_by_field_name("arguments")?;
    (arguments.named_child_count() > 0)
        .then(|| arguments.named_child(0))
        .flatten()
}

pub(super) fn foreach_findings(parsed: &ParsedFile) -> Vec<Finding> {
    if !parsed.text.contains("forEach") || !parsed.text.contains("async") {
        return Vec::new();
    }
    parsed
        .nodes_of(&["call_expression"])
        .into_iter()
        .filter(|call| method_name(parsed, *call) == Some("forEach") && is_async_callback(first_arg(*call)))
        .map(|call| error(parsed, CHECK_ID, line_of(call), FOREACH_MSG))
        .collect()
}

pub(super) fn promise_findings(parsed: &ParsedFile) -> Vec<Finding> {
    if !parsed.text.contains("Promise") || !parsed.text.contains("async") {
        return Vec::new();
    }
    parsed
        .nodes_of(&["new_expression"])
        .into_iter()
        .filter(|expression| {
            constructor_name(parsed, *expression) == Some("Promise") && is_async_callback(first_arg(*expression))
        })
        .map(|expression| error(parsed, CHECK_ID, line_of(expression), PROMISE_MSG))
        .collect()
}

fn is_empty_block(body: Node<'_>) -> bool {
    body.kind() == "statement_block" && !named_children(body).into_iter().any(|child| child.kind() != "comment")
}

fn is_silent_catch_handler(node: Option<Node<'_>>) -> bool {
    let Some(node) = node else {
        return false;
    };
    let target = unwrap_parens(node);
    CALLBACK_KINDS.contains(&target.kind()) && target.child_by_field_name("body").is_some_and(is_empty_block)
}

fn is_dynamic_import(parsed: &ParsedFile, call: Node<'_>) -> bool {
    call.child_by_field_name("function")
        .filter(|function| function.kind() == "member_expression")
        .and_then(|function| function.child_by_field_name("object"))
        .is_some_and(|object| parsed.node_text(object).contains("import("))
}

pub(super) fn silent_catch_findings(parsed: &ParsedFile) -> Vec<Finding> {
    if !parsed.text.contains(".catch(") {
        return Vec::new();
    }
    parsed
        .nodes_of(&["call_expression"])
        .into_iter()
        .filter(|call| method_name(parsed, *call) == Some("catch") && !is_dynamic_import(parsed, *call))
        .filter(|call| is_silent_catch_handler(first_arg(*call)))
        .map(|call| warning(parsed, CHECK_ID, line_of(call), SILENT_CATCH_MSG))
        .collect()
}

fn is_passthrough_catch(parsed: &ParsedFile, body: Node<'_>, error_name: &str) -> bool {
    let statements = named_children(body);
    if statements.len() != 1 || statements[0].kind() != "throw_statement" || statements[0].named_child_count() == 0 {
        return false;
    }
    statements[0]
        .named_child(0)
        .is_some_and(|thrown| thrown.kind() == "identifier" && parsed.node_text(thrown) == error_name)
}

fn is_error_ref(parsed: &ParsedFile, node: Node<'_>, error_name: &str) -> bool {
    if node.kind() == "shorthand_property_identifier" {
        return parsed.node_text(node) == error_name;
    }
    if node.kind() != "identifier" || parsed.node_text(node) != error_name {
        return false;
    }
    node.parent().is_none_or(|parent| {
        parent.kind() != "member_expression" || parent.child_by_field_name("property") != Some(node)
    })
}

fn preserves_cause(parsed: &ParsedFile, arguments: Node<'_>, error_name: &str) -> bool {
    subtree_nodes(arguments).into_iter().any(|node| {
        (node.kind() == "pair" && node.child_by_field_name("key").map(|key| parsed.node_text(key)) == Some("cause"))
            || is_error_ref(parsed, node, error_name)
    })
}

fn lost_cause_finding(parsed: &ParsedFile, node: Node<'_>, error_name: &str) -> Option<Finding> {
    if node.kind() != "throw_statement" || node.named_child_count() == 0 {
        return None;
    }
    let thrown = unwrap_parens(node.named_child(0)?);
    if thrown.kind() != "new_expression" {
        return None;
    }
    let constructor = thrown
        .child_by_field_name("constructor")
        .map(|constructor| parsed.node_text(constructor))
        .unwrap_or("");
    if !BUILTIN_ERROR_CTORS.contains(&constructor)
        || thrown
            .child_by_field_name("arguments")
            .is_some_and(|arguments| preserves_cause(parsed, arguments, error_name))
    {
        return None;
    }
    let message = format!("preserve the original error with '{{ cause: {error_name} }}' when wrapping exceptions");
    Some(warning(parsed, CHECK_ID, line_of(node), message))
}

fn lost_cause_throws(parsed: &ParsedFile, body: Node<'_>, error_name: &str) -> Vec<Finding> {
    owned_nodes(body, SCRIPT_FUNCTION_KINDS)
        .into_iter()
        .filter_map(|node| lost_cause_finding(parsed, node, error_name))
        .collect()
}

pub(super) fn error_findings(parsed: &ParsedFile) -> Vec<Finding> {
    if !parsed.text.contains("catch") {
        return Vec::new();
    }
    let mut findings = Vec::new();
    for clause in parsed.nodes_of(&["catch_clause"]) {
        let Some(parameter) = clause.child_by_field_name("parameter") else {
            continue;
        };
        let Some(body) = clause.child_by_field_name("body") else {
            continue;
        };
        if parameter.kind() != "identifier" {
            continue;
        }
        let error_name = parsed.node_text(parameter);
        if is_passthrough_catch(parsed, body, error_name) {
            findings.push(warning(parsed, CHECK_ID, line_of(clause), PASSTHROUGH_MSG));
        } else {
            findings.extend(lost_cause_throws(parsed, body, error_name));
        }
    }
    findings
}
