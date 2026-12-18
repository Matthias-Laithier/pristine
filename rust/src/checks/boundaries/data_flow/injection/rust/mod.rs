use super::{CHECK_ID, has_identifier};
use crate::checks::boundaries::data_flow::common::{first_non_comment_child, in_rust_test_scope};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{ParsedFile, line_of, named_children};
use tree_sitter::Node;

const SQL_KEYWORDS: &[&str] = &["SELECT", "INSERT", "UPDATE", "DELETE", "DROP", "WHERE", "FROM"];
pub(super) const SQL_MESSAGE: &str =
    "SQL built with format!() is passed to a query; use bound parameters instead of interpolating values";
const SHELLS: &[&str] = &["sh", "bash", "/bin/sh", "/bin/bash"];
pub(super) const SHELL_MESSAGE: &str =
    "shell command chains '-c' with a dynamic argument; use a fixed program and direct arguments instead";
fn finding(parsed: &ParsedFile, line: usize, message: &'static str) -> Finding {
    Finding::code(parsed.path.clone(), line, CHECK_ID, Severity::Error, message)
}

pub fn scan_rust(parsed: &ParsedFile) -> Vec<Finding> {
    let text = &parsed.text;
    let methods = ["query", "execute", "query_as"];
    let may_sql = has_identifier(text, "format") && methods.iter().any(|method| has_identifier(text, method));
    let may_shell = has_identifier(text, "Command") && text.contains("-c");
    if !may_sql && !may_shell {
        return Vec::new();
    }
    let mut findings = Vec::new();
    for call in parsed.nodes_of(&["call_expression"]) {
        let sql = if may_sql { sql_query_message(parsed, call) } else { None };
        let shell = if may_shell && !skips_chained_call(call) {
            shell_chain_line(parsed, call)
        } else {
            None
        };
        if (sql.is_none() && shell.is_none()) || in_rust_test_scope(parsed, call, is_rust_test_attribute) {
            continue;
        }
        findings.extend(sql.map(|message| finding(parsed, line_of(call), message)));
        findings.extend(shell.map(|line| finding(parsed, line, SHELL_MESSAGE)));
    }
    findings.sort_by_key(|finding| finding.line);
    findings
}

pub(super) fn compact(parsed: &ParsedFile, node: Option<Node<'_>>) -> String {
    parsed.text_of(node).unwrap_or("").split_whitespace().collect()
}

fn is_rust_test_attribute(text: &str) -> bool {
    let compact: String = text.chars().filter(|character| !character.is_whitespace()).collect();
    ["#[cfg(test)]", "#![cfg(test)]", "#[test]", "#[tokio::test]"].contains(&compact.as_str())
}

fn unwrap_expression(mut node: Node<'_>) -> Node<'_> {
    while matches!(node.kind(), "reference_expression" | "parenthesized_expression") {
        let Some(inner) = named_children(node).first().copied() else {
            break;
        };
        node = inner;
    }
    node
}

fn sql_format(parsed: &ParsedFile, node: Node<'_>) -> bool {
    let node = unwrap_expression(node);
    if node.kind() != "macro_invocation" || parsed.text_of(node.child_by_field_name("macro")) != Some("format") {
        return false;
    }
    let tokens = named_children(node)
        .into_iter()
        .find(|child| child.kind() == "token_tree");
    let literal = tokens.and_then(|tokens| {
        named_children(tokens)
            .into_iter()
            .find(|child| matches!(child.kind(), "string_literal" | "raw_string_literal"))
    });
    let Some(literal) = literal else {
        return false;
    };
    let uppercase = parsed.node_text(literal).to_ascii_uppercase();
    uppercase
        .split(|character: char| !character.is_ascii_alphanumeric() && character != '_')
        .any(|word| SQL_KEYWORDS.contains(&word))
}

fn is_sql_call(parsed: &ParsedFile, call: Node<'_>) -> bool {
    let Some(function) = call.child_by_field_name("function") else {
        return false;
    };
    match function.kind() {
        "field_expression" => parsed
            .text_of(function.child_by_field_name("field"))
            .is_some_and(|method| matches!(method, "query" | "execute" | "query_as")),
        "scoped_identifier" => {
            matches!(
                compact(parsed, Some(function)).trim_start_matches("::"),
                "sqlx::query" | "sqlx::query_as"
            )
        }
        _ => false,
    }
}

pub(super) fn sql_query_message(parsed: &ParsedFile, call: Node<'_>) -> Option<&'static str> {
    if !is_sql_call(parsed, call) {
        return None;
    }
    let arguments = call.child_by_field_name("arguments")?;
    let interpolated = named_children(arguments)
        .into_iter()
        .any(|argument| sql_format(parsed, argument));
    interpolated.then_some(SQL_MESSAGE)
}

fn string_value<'a>(parsed: &'a ParsedFile, node: Node<'_>) -> Option<&'a str> {
    if node.kind() != "string_literal" {
        return None;
    }
    parsed.node_text(node).strip_prefix('"')?.strip_suffix('"')
}

fn is_shell_base(parsed: &ParsedFile, call: Node<'_>) -> bool {
    let callee = compact(parsed, call.child_by_field_name("function"));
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

pub(super) fn shell_chain_line(parsed: &ParsedFile, call: Node<'_>) -> Option<usize> {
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

pub(super) fn skips_chained_call(call: Node<'_>) -> bool {
    is_chain_receiver(call)
}
