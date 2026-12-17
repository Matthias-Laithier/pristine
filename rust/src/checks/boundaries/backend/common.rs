use std::borrow::Cow;

use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::subtree_nodes;
use crate::syntax::{ParsedFile, children_by_field, named_children};

pub use crate::clients::syntax::{import_bindings, qualified_callee};

pub type Bindings = FxHashMap<String, String>;
pub type Names<'a> = FxHashSet<&'a str>;
pub type Keywords<'a, 'tree> = FxHashMap<&'a str, Node<'tree>>;

pub const FUNCTION: &str = "function_definition";
pub const DECORATED: &str = "decorated_definition";
pub const CALL: &str = "call";
pub const SCOPE_BREAK: &[&str] = &["function_definition", "lambda"];
pub const PY_SCOPE_BREAK: &[&str] = &["function_definition", "lambda", "class_definition"];

#[inline]
pub fn text<'a>(parsed: &'a ParsedFile, node: Option<Node<'_>>) -> &'a str {
    parsed.text_of(node).unwrap_or("")
}

#[inline]
pub fn children(node: Node<'_>) -> Vec<Node<'_>> {
    named_children(node)
}

#[inline]
pub fn field_children<'tree>(node: Node<'tree>, field: &str) -> Vec<Node<'tree>> {
    children_by_field(node, field)
}

#[inline]
pub fn callee<'a>(parsed: &'a ParsedFile, call: Node<'_>) -> Cow<'a, str> {
    crate::syntax::calls::callee_of(&parsed.text, call)
}

#[inline]
pub fn head(callee: &str) -> &str {
    callee.split('.').next().unwrap_or("")
}

#[inline]
pub fn tail(callee: &str) -> &str {
    callee.rsplit('.').next().unwrap_or("")
}

#[inline]
pub fn arguments(call: Node<'_>) -> Vec<Node<'_>> {
    call.child_by_field_name("arguments").map(children).unwrap_or_default()
}

#[inline]
pub fn arguments_without_comments(call: Node<'_>) -> Vec<Node<'_>> {
    arguments(call)
        .into_iter()
        .filter(|node| node.kind() != "comment")
        .collect()
}

pub fn keyword_values<'a, 'tree>(parsed: &'a ParsedFile, arguments: &[Node<'tree>]) -> Keywords<'a, 'tree> {
    let mut result = FxHashMap::default();
    for &argument in arguments {
        if argument.kind() != "keyword_argument" {
            continue;
        }
        let name = argument
            .child_by_field_name("name")
            .map(|node| parsed.node_text(node))
            .unwrap_or("");
        let value = argument.child_by_field_name("value").unwrap_or(argument);
        result.insert(name, value);
    }
    result
}

#[inline]
pub fn positional_arguments<'tree>(arguments: &[Node<'tree>]) -> Vec<Node<'tree>> {
    arguments
        .iter()
        .copied()
        .filter(|argument| argument.kind() != "keyword_argument")
        .collect()
}

pub fn call_arg_or_kw<'tree>(
    parsed: &ParsedFile,
    call: Node<'tree>,
    key: &str,
    prefer_kw: bool,
) -> Option<Node<'tree>> {
    let arguments = arguments_without_comments(call);
    let keywords = keyword_values(parsed, &arguments);
    let keyword = keywords.get(key).copied();
    if prefer_kw && keyword.is_some() {
        return keyword;
    }
    positional_arguments(&arguments).first().copied().or(keyword)
}

#[inline]
pub fn decorator_expr(decorator: Node<'_>) -> Option<Node<'_>> {
    decorator.named_child(0)
}

#[inline]
pub fn is_attr_name(node: Node<'_>) -> bool {
    node.parent()
        .is_some_and(|parent| parent.kind() == "attribute" && parent.child_by_field_name("attribute") == Some(node))
}

pub fn type_names<'a>(parsed: &'a ParsedFile, node: Option<Node<'_>>) -> Names<'a> {
    let Some(node) = node else {
        return Names::default();
    };
    subtree_nodes(node)
        .into_iter()
        .filter(|child| {
            child.kind() == "identifier"
                && child.parent().is_none_or(|parent| {
                    parent.kind() != "attribute" || parent.child_by_field_name("attribute") == Some(*child)
                })
        })
        .map(|child| parsed.node_text(child))
        .collect()
}

pub fn param_name<'a>(parsed: &'a ParsedFile, param: Node<'_>) -> &'a str {
    let mut name = param.child_by_field_name("name");
    if name.is_none() && param.kind() == "typed_parameter" {
        name = children(param).into_iter().find(|child| child.kind() == "identifier");
    }
    text(parsed, name)
}

#[inline]
pub fn trim_parens_space(value: &str) -> &str {
    value.trim_matches(|character| matches!(character, '(' | ')' | ' '))
}

#[inline]
pub fn finding(
    parsed: &ParsedFile,
    line: usize,
    check_id: &str,
    severity: Severity,
    message: impl Into<String>,
) -> Finding {
    Finding::code(parsed.path.clone(), line, check_id, severity, message)
}

#[inline]
pub fn sorted(mut findings: Vec<Finding>) -> Vec<Finding> {
    if findings.len() > 1 {
        findings.sort_by_key(|finding| finding.line);
    }
    findings
}

pub fn unwrap_expr(mut node: Option<Node<'_>>) -> Option<Node<'_>> {
    while let Some(current) = node {
        if !matches!(current.kind(), "await" | "parenthesized_expression") {
            return Some(current);
        }
        node = current.named_child(0);
    }
    None
}

#[inline]
pub fn string_content(parsed: &ParsedFile, node: Node<'_>) -> String {
    children(node)
        .into_iter()
        .filter(|child| child.kind() == "string_content")
        .map(|child| parsed.node_text(child))
        .collect()
}
