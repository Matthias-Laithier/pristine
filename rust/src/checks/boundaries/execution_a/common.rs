use std::borrow::Cow;

use rustc_hash::FxHashMap;
use tree_sitter::Node;

use crate::reports::findings::{Finding, Severity};
use crate::syntax::{CALL_KINDS, COMMENT_KINDS, ParsedFile, named_children};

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

pub fn binding_target(binding: &str, tail: &str) -> String {
    if tail.is_empty() {
        return binding.to_string();
    }
    format!("{binding}/{}", tail.replace('.', "/"))
}

#[inline]
pub fn python_bindings(parsed: &ParsedFile) -> Bindings {
    crate::syntax::python_calls::import_bindings(parsed)
        .into_iter()
        .collect()
}

pub fn compact(parsed: &ParsedFile, node: Option<Node<'_>>) -> String {
    crate::clients::syntax::compact_text(parsed, node)
}

#[inline]
pub fn compact_node(parsed: &ParsedFile, node: Node<'_>) -> String {
    compact(parsed, Some(node))
}

pub fn normalized(parsed: &ParsedFile, node: Node<'_>) -> String {
    let value = parsed.node_text(node);
    let joined: String = value.split_whitespace().collect::<Vec<_>>().join(" ");
    joined.trim_end_matches(';').to_string()
}

pub fn enclosing_function(node: Node<'_>) -> Option<Node<'_>> {
    crate::clients::script_calls::enclosing_function(node)
}

pub fn keyword_values<'a, 'tree>(parsed: &'a ParsedFile, arguments: &[Node<'tree>]) -> FxHashMap<&'a str, Node<'tree>> {
    arguments
        .iter()
        .filter(|argument| argument.kind() == "keyword_argument")
        .map(|argument| {
            let name = text(parsed, argument.child_by_field_name("name"));
            let value = argument.child_by_field_name("value").unwrap_or(*argument);
            (name, value)
        })
        .collect()
}

pub fn positional_arguments<'tree>(arguments: &[Node<'tree>]) -> Vec<Node<'tree>> {
    crate::syntax::python_calls::positional_arguments(arguments)
}

#[inline]
pub fn is_none_node(parsed: &ParsedFile, node: Node<'_>) -> bool {
    parsed.node_text(node).trim_matches(|ch| matches!(ch, '(' | ')' | ' ')) == "None"
}

#[inline]
pub fn tail(value: &str) -> &str {
    value.rsplit('.').next().unwrap_or("")
}

pub fn node_tail(parsed: &ParsedFile, node: Node<'_>) -> String {
    tail(parsed.node_text(node)).to_string()
}

pub fn async_token(node: Node<'_>) -> bool {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if child.kind() == "async" {
            return true;
        }
    }
    false
}

pub fn statements_of(body: Node<'_>) -> Vec<Node<'_>> {
    named_children(body)
        .into_iter()
        .filter(|node| !COMMENT_KINDS.contains(&node.kind()))
        .collect()
}

pub fn children_if<'tree>(node: Node<'tree>, kinds: &[&str]) -> Vec<Node<'tree>> {
    if !kinds.contains(&node.kind()) {
        return vec![node];
    }
    named_children(node)
}

pub fn unwrapped<'tree>(mut node: Option<Node<'tree>>, kinds: &[&str]) -> Option<Node<'tree>> {
    while let Some(current) = node {
        if !kinds.contains(&current.kind()) {
            return Some(current);
        }
        node = named_children(current).first().copied();
    }
    None
}

pub fn first_child_if<'tree>(node: Node<'tree>, kinds: &[&str]) -> Node<'tree> {
    if !kinds.contains(&node.kind()) {
        return node;
    }
    named_children(node).first().copied().unwrap_or(node)
}

pub fn body_text(parsed: &ParsedFile, statements: &[Node<'_>]) -> Option<String> {
    match statements {
        [] => Some(String::new()),
        [statement] => Some(normalized(parsed, *statement)),
        _ => None,
    }
}

pub fn call_function(statement: Node<'_>) -> Option<Node<'_>> {
    let expressions = children_if(statement, &["expression_statement"]);
    match expressions.as_slice() {
        [expression] if CALL_KINDS.contains(&expression.kind()) => expression.child_by_field_name("function"),
        _ => None,
    }
}

pub fn exception_head(parsed: &ParsedFile, caught: Option<Node<'_>>) -> String {
    match caught {
        Some(caught) => format!("except {}", normalized(parsed, caught)),
        None => "except".to_string(),
    }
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

macro_rules! check_finding {
    ($parsed:expr, $line:expr, $severity:expr, $message:expr $(,)?) => {
        $crate::checks::boundaries::execution_a::common::finding($parsed, CHECK_ID, $line, $severity, $message)
    };
}

pub(crate) use check_finding;

fn is_rust_test_attribute(text: &str) -> bool {
    let compact: String = text.chars().filter(|character| !character.is_whitespace()).collect();
    matches!(
        compact.as_str(),
        "#[cfg(test)]" | "#![cfg(test)]" | "#[test]" | "#[tokio::test]" | "#[async_std::test]" | "#[rstest]"
    ) || compact.starts_with("#[cfg(all(test")
        || compact.starts_with("#![cfg(all(test")
}

fn has_rust_test_attribute(parsed: &ParsedFile, item: Node<'_>) -> bool {
    std::iter::successors(item.prev_named_sibling(), |node| node.prev_named_sibling())
        .take_while(|node| matches!(node.kind(), "attribute_item" | "line_comment" | "block_comment"))
        .any(|attribute| attribute.kind() == "attribute_item" && is_rust_test_attribute(parsed.node_text(attribute)))
}

pub fn rust_test_scope(parsed: &ParsedFile, node: Node<'_>) -> bool {
    if parsed.is_test {
        return true;
    }
    std::iter::successors(Some(node), |item| item.parent())
        .any(|item| matches!(item.kind(), "mod_item" | "function_item") && has_rust_test_attribute(parsed, item))
}

#[cfg(test)]
pub use super::test_support::{assert_lines, line_numbers, lines, parse, script_language};
