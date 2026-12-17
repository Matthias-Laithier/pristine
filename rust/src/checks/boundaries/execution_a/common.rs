//! Shared helpers for the execution-a boundary checks.

use std::borrow::Cow;

use rustc_hash::FxHashMap;
use tree_sitter::Node;

use crate::reports::findings::{Finding, Severity};
use crate::syntax::{CALL_KINDS, COMMENT_KINDS, FUNCTION_KINDS, ParsedFile, named_children};

pub type Bindings = FxHashMap<String, String>;

#[inline]
pub fn text<'a>(parsed: &'a ParsedFile, node: Option<Node<'_>>) -> &'a str {
    parsed.text_of(node).unwrap_or("")
}

#[inline]
pub fn callee<'a>(parsed: &'a ParsedFile, call: Node<'_>) -> Cow<'a, str> {
    crate::syntax::calls::callee_of(&parsed.text, call)
}

#[inline]
pub fn qualified(callee: &str, bindings: &Bindings) -> Option<String> {
    crate::clients::syntax::qualified_callee(callee, bindings)
}

#[inline]
pub fn python_bindings(parsed: &ParsedFile) -> Bindings {
    crate::syntax::python_calls::import_bindings(parsed)
        .into_iter()
        .collect()
}

pub fn compact(parsed: &ParsedFile, node: Option<Node<'_>>) -> String {
    let value = text(parsed, node);
    if value.bytes().any(|byte| matches!(byte, b' ' | b'\n' | b'\t' | b'\r')) {
        value.split_whitespace().collect()
    } else {
        value.to_string()
    }
}

#[inline]
pub fn compact_node(parsed: &ParsedFile, node: Node<'_>) -> String {
    compact(parsed, Some(node))
}

/// Collapses all whitespace runs and drops trailing semicolons.
pub fn normalized(parsed: &ParsedFile, node: Node<'_>) -> String {
    let value = parsed.node_text(node);
    let joined: String = value.split_whitespace().collect::<Vec<_>>().join(" ");
    joined.trim_end_matches(';').to_string()
}

pub fn enclosing_function(node: Node<'_>) -> Option<Node<'_>> {
    let mut ancestor = node.parent();
    while let Some(current) = ancestor {
        if FUNCTION_KINDS.contains(&current.kind()) {
            return Some(current);
        }
        ancestor = current.parent();
    }
    None
}

pub fn keyword_values<'a, 'tree>(parsed: &'a ParsedFile, arguments: &[Node<'tree>]) -> FxHashMap<&'a str, Node<'tree>> {
    let mut result = FxHashMap::default();
    for &argument in arguments {
        if argument.kind() != "keyword_argument" {
            continue;
        }
        let name = text(parsed, argument.child_by_field_name("name"));
        let value = argument.child_by_field_name("value").unwrap_or(argument);
        result.insert(name, value);
    }
    result
}

pub fn positional_arguments<'tree>(arguments: &[Node<'tree>]) -> Vec<Node<'tree>> {
    arguments
        .iter()
        .copied()
        .filter(|argument| argument.kind() != "keyword_argument")
        .collect()
}

#[inline]
pub fn is_none_node(parsed: &ParsedFile, node: Node<'_>) -> bool {
    parsed.node_text(node).trim_matches(|ch| matches!(ch, '(' | ')' | ' ')) == "None"
}

#[inline]
pub fn tail(value: &str) -> &str {
    value.rsplit('.').next().unwrap_or("")
}

pub fn statements_of(body: Node<'_>) -> Vec<Node<'_>> {
    named_children(body)
        .into_iter()
        .filter(|node| !COMMENT_KINDS.contains(&node.kind()))
        .collect()
}

pub fn body_text(parsed: &ParsedFile, statements: &[Node<'_>]) -> Option<String> {
    if statements.len() > 1 {
        return None;
    }
    Some(
        statements
            .first()
            .map(|node| normalized(parsed, *node))
            .unwrap_or_default(),
    )
}

pub fn call_function(statement: Node<'_>) -> Option<Node<'_>> {
    let expressions = if statement.kind() == "expression_statement" {
        named_children(statement)
    } else {
        vec![statement]
    };
    if expressions.len() != 1 || !CALL_KINDS.contains(&expressions[0].kind()) {
        return None;
    }
    expressions[0].child_by_field_name("function")
}

#[inline]
pub fn finding(
    parsed: &ParsedFile,
    check_id: &'static str,
    line: usize,
    severity: Severity,
    message: impl Into<String>,
) -> Finding {
    Finding::code(parsed.path.clone(), line, check_id, severity, message)
}

#[cfg(test)]
pub fn parse(path: &str, language: crate::syntax::Language, source: &str) -> ParsedFile {
    let is_test = crate::files::path_roles::is_test_path(path);
    ParsedFile::parse(path.to_string(), language, source.to_string(), is_test).expect("parse fixture")
}
