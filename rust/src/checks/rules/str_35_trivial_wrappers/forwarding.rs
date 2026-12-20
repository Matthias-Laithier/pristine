use tree_sitter::Node;

use crate::syntax::{ParsedFile, named_children};

use super::COMMENT_KINDS;

pub(super) fn extract_simple_params<'a>(parsed: &'a ParsedFile, params: Node<'a>) -> Option<(bool, Vec<&'a str>)> {
    let mut has_self = false;
    let mut names = Vec::new();
    for child in named_children(params) {
        if child.kind() == "self_parameter" {
            has_self = true;
            continue;
        }
        names.push(simple_param_name(parsed, child)?);
    }
    Some((has_self, names))
}

fn simple_param_name<'a>(parsed: &'a ParsedFile, child: Node<'a>) -> Option<&'a str> {
    if child.kind() != "parameter" {
        return None;
    }
    let pattern = child.child_by_field_name("pattern")?;
    (pattern.kind() == "identifier").then(|| parsed.node_text(pattern))
}

pub(super) fn single_body_call(body: Node<'_>) -> Option<Node<'_>> {
    let items: Vec<Node<'_>> = named_children(body)
        .into_iter()
        .filter(|child| !COMMENT_KINDS.contains(&child.kind()))
        .collect();
    if items.len() != 1 {
        return None;
    }
    let expr = match items[0].kind() {
        "return_expression" => items[0].named_child(0)?,
        "call_expression" => items[0],
        _ => return None,
    };
    (expr.kind() == "call_expression").then_some(expr)
}

pub(super) fn matching_callee<'a>(
    parsed: &'a ParsedFile,
    call: Node<'a>,
    has_self: bool,
    fn_name: &str,
) -> Option<(&'a str, &'a str)> {
    let function = call.child_by_field_name("function")?;
    if function.kind() == "generic_function" {
        return None;
    }
    let (display, terminal) = if has_self {
        self_callee(parsed, function)?
    } else {
        free_callee(parsed, function)?
    };
    let valid = terminal != fn_name && terminal.starts_with(|ch: char| ch.is_ascii_lowercase() || ch == '_');
    valid.then_some((display, terminal))
}

fn self_callee<'a>(parsed: &'a ParsedFile, function: Node<'a>) -> Option<(&'a str, &'a str)> {
    if function.kind() != "field_expression" || function.child_by_field_name("value")?.kind() != "self" {
        return None;
    }
    let field = parsed.node_text(function.child_by_field_name("field")?);
    Some((parsed.node_text(function), field))
}

fn free_callee<'a>(parsed: &'a ParsedFile, function: Node<'a>) -> Option<(&'a str, &'a str)> {
    if !matches!(function.kind(), "identifier" | "scoped_identifier") {
        return None;
    }
    let text = parsed.node_text(function);
    let tail = text.rsplit("::").next().unwrap_or(text);
    Some((text, tail))
}

pub(super) fn args_match_params(parsed: &ParsedFile, call: Node<'_>, params: &[&str]) -> bool {
    let Some(arguments) = call.child_by_field_name("arguments") else {
        return false;
    };
    let args = named_children(arguments);
    if args.len() != params.len() {
        return false;
    }
    args.iter()
        .zip(params.iter())
        .all(|(arg, param)| arg.kind() == "identifier" && parsed.node_text(*arg) == *param)
}
