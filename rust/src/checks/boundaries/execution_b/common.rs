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

pub fn callee_of<'text>(parsed: &'text ParsedFile, call: Node<'_>) -> Cow<'text, str> {
    syntax_callee_of(&parsed.text, call)
}

pub fn qualified_callee(callee: &str, bindings: &Bindings) -> Option<String> {
    crate::clients::syntax::qualified_callee(callee, bindings)
}

pub fn qualified_call(parsed: &ParsedFile, call: Node<'_>, bindings: &Bindings) -> Option<String> {
    qualified_callee(callee_of(parsed, call).as_ref(), bindings)
}

pub fn expression_head<'text>(parsed: &'text ParsedFile, node: Node<'_>) -> Cow<'text, str> {
    if node.kind() == "call" {
        callee_of(parsed, node)
    } else {
        parsed.node_text(node).into()
    }
}

pub fn call_arguments(call: Node<'_>) -> Vec<Node<'_>> {
    call.child_by_field_name("arguments")
        .map(|arguments| {
            named_children(arguments)
                .into_iter()
                .filter(|child| child.kind() != "comment")
                .collect()
        })
        .unwrap_or_default()
}

pub fn keyword_values<'text, 'tree>(parsed: &'text ParsedFile, arguments: &[Node<'tree>]) -> Keywords<'text, 'tree> {
    let mut values = FxHashMap::default();
    for &argument in arguments
        .iter()
        .filter(|argument| argument.kind() == "keyword_argument")
    {
        let name = argument
            .child_by_field_name("name")
            .map_or("", |node| parsed.node_text(node));
        values.insert(name, argument.child_by_field_name("value").unwrap_or(argument));
    }
    values
}

pub fn positional_arguments<'tree>(arguments: &[Node<'tree>]) -> Vec<Node<'tree>> {
    arguments
        .iter()
        .copied()
        .filter(|argument| argument.kind() != "keyword_argument")
        .collect()
}

pub fn base_name<'text>(parsed: &'text ParsedFile, node: Node<'_>) -> &'text str {
    let target = node
        .child_by_field_name("value")
        .filter(|_| node.kind() == "subscript")
        .unwrap_or(node);
    tail(parsed.node_text(target))
}

pub fn tail(text: &str) -> &str {
    text.rsplit('.').next().unwrap_or("")
}

pub fn error(parsed: &ParsedFile, check_id: &'static str, line: usize, message: impl Into<String>) -> Finding {
    Finding::code(parsed.path.clone(), line, check_id, Severity::Error, message)
}

pub fn warning(parsed: &ParsedFile, check_id: &'static str, line: usize, message: impl Into<String>) -> Finding {
    Finding::code(parsed.path.clone(), line, check_id, Severity::Warning, message)
}

pub fn unwrap_parens<'tree>(mut node: Node<'tree>) -> Node<'tree> {
    while node.kind() == "parenthesized_expression" {
        let Some(child) = node.named_child(0) else {
            break;
        };
        node = child;
    }
    node
}
