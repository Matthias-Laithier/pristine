use std::borrow::Cow;

use rustc_hash::FxHashMap;
use tree_sitter::Node;

use crate::reports::findings::{Finding, Severity};
use crate::syntax::calls::callee_of as syntax_callee_of;
use crate::syntax::{ParsedFile, named_children};

pub type Bindings = FxHashMap<String, String>;
pub type Keywords<'text, 'tree> = FxHashMap<&'text str, Node<'tree>>;

pub const SCRIPT_FUNCTION_KINDS: &[&str] = &[
    "function_definition",
    "function_declaration",
    "generator_function_declaration",
    "method_definition",
    "lambda",
    "arrow_function",
    "function_expression",
    "generator_function",
];

#[inline]
pub fn children(node: Node<'_>) -> Vec<Node<'_>> {
    named_children(node)
}

#[inline]
pub fn named_child<'tree>(node: Node<'tree>, index: u32) -> Option<Node<'tree>> {
    if (index as usize) < node.named_child_count() {
        node.named_child(index)
    } else {
        None
    }
}

#[inline]
pub fn first_named<'tree>(node: Node<'tree>) -> Option<Node<'tree>> {
    named_child(node, 0)
}

#[inline]
pub fn arguments(call: Node<'_>) -> Vec<Node<'_>> {
    call.child_by_field_name("arguments").map(children).unwrap_or_default()
}

#[inline]
pub fn callee_of<'text>(parsed: &'text ParsedFile, call: Node<'_>) -> Cow<'text, str> {
    syntax_callee_of(&parsed.text, call)
}

#[inline]
pub fn import_bindings(parsed: &ParsedFile) -> Bindings {
    crate::clients::syntax::import_bindings(parsed)
}

#[inline]
pub fn qualified_callee(callee: &str, bindings: &Bindings) -> Option<String> {
    crate::clients::syntax::qualified_callee(callee, bindings)
}

#[inline]
pub fn qualified_call(parsed: &ParsedFile, call: Node<'_>, bindings: &Bindings) -> Option<String> {
    qualified_callee(callee_of(parsed, call).as_ref(), bindings)
}

#[inline]
pub fn qualified_or_raw(parsed: &ParsedFile, call: Node<'_>, bindings: &Bindings) -> String {
    let raw = callee_of(parsed, call);
    qualified_callee(raw.as_ref(), bindings).unwrap_or_else(|| raw.into_owned())
}

pub fn keyword_values<'text, 'tree>(parsed: &'text ParsedFile, arguments: &[Node<'tree>]) -> Keywords<'text, 'tree> {
    let mut values = FxHashMap::default();
    for &argument in arguments {
        if argument.kind() != "keyword_argument" {
            continue;
        }
        let name = argument
            .child_by_field_name("name")
            .map(|node| parsed.node_text(node))
            .unwrap_or("");
        let value = argument.child_by_field_name("value").unwrap_or(argument);
        values.insert(name, value);
    }
    values
}

#[inline]
pub fn positional_arguments<'tree>(arguments: &[Node<'tree>]) -> Vec<Node<'tree>> {
    arguments
        .iter()
        .copied()
        .filter(|argument| argument.kind() != "keyword_argument")
        .collect()
}

#[inline]
pub fn tail(text: &str) -> &str {
    text.rsplit('.').next().unwrap_or("")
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

#[inline]
pub fn unwrap_parens<'tree>(mut node: Node<'tree>) -> Node<'tree> {
    while node.kind() == "parenthesized_expression" && node.named_child_count() > 0 {
        let Some(child) = first_named(node) else {
            break;
        };
        node = child;
    }
    node
}
