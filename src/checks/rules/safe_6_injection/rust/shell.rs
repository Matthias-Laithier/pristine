use tree_sitter::Node;

use crate::checks::boundaries::data_flow::common::first_non_comment_child;
use crate::syntax::{ParsedFile, line_of};

const SHELLS: &[&str] = &["sh", "bash", "/bin/sh", "/bin/bash"];
pub(crate) const SHELL_MESSAGE: &str =
    "shell command chains '-c' with a dynamic argument; use a fixed program and direct arguments instead";

fn compact(parsed: &ParsedFile, node: Option<Node<'_>>) -> String {
    parsed.text_of(node).unwrap_or("").split_whitespace().collect()
}

fn string_value<'a>(parsed: &'a ParsedFile, node: Node<'_>) -> Option<&'a str> {
    if node.kind() != "string_literal" {
        return None;
    }
    parsed.node_text(node).strip_prefix('"')?.strip_suffix('"')
}

fn is_shell_base(parsed: &ParsedFile, call: Node<'_>) -> bool {
    let Some(function) = call.child_by_field_name("function") else {
        return false;
    };
    if !parsed.node_text(function).contains("Command") {
        return false;
    }
    let callee = compact(parsed, Some(function));
    let callee = callee.trim_start_matches("::");
    if callee != "Command::new" && !callee.ends_with("::Command::new") {
        return false;
    }
    let Some(argument) = call.child_by_field_name("arguments").and_then(first_non_comment_child) else {
        return false;
    };
    string_value(parsed, argument).is_some_and(|program| SHELLS.contains(&program))
}

fn is_chain_receiver(call: Node<'_>) -> bool {
    let Some(function) = call.parent().filter(|parent| parent.kind() == "field_expression") else {
        return false;
    };
    function.child_by_field_name("value") == Some(call)
        && function.parent().is_some_and(|parent| {
            parent.kind() == "call_expression" && parent.child_by_field_name("function") == Some(function)
        })
}

fn record_shell_argument(parsed: &ParsedFile, call: Node<'_>, dash_c: &mut bool, dynamic: &mut bool) {
    let Some(argument) = call.child_by_field_name("arguments").and_then(first_non_comment_child) else {
        return;
    };
    if string_value(parsed, argument) == Some("-c") {
        *dash_c = true;
    } else if !matches!(argument.kind(), "string_literal" | "raw_string_literal") {
        *dynamic = true;
    }
}

fn dynamic_shell_line(parsed: &ParsedFile, call: Node<'_>, dash_c: bool, dynamic: bool) -> Option<usize> {
    (is_shell_base(parsed, call) && dash_c && dynamic).then(|| line_of(call))
}

pub(crate) fn shell_chain_line(parsed: &ParsedFile, call: Node<'_>) -> Option<usize> {
    let mut current = call;
    let mut dash_c = false;
    let mut dynamic = false;
    loop {
        let function = current.child_by_field_name("function")?;
        if function.kind() != "field_expression" {
            return dynamic_shell_line(parsed, current, dash_c, dynamic);
        }
        if parsed.text_of(function.child_by_field_name("field")) == Some("arg") {
            record_shell_argument(parsed, current, &mut dash_c, &mut dynamic);
        }
        current = function.child_by_field_name("value")?;
        if current.kind() != "call_expression" {
            return None;
        }
    }
}

pub(crate) fn skips_chained_call(call: Node<'_>) -> bool {
    is_chain_receiver(call)
}
