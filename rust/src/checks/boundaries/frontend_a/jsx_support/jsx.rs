use std::borrow::Cow;

use tree_sitter::Node;

use crate::files::is_test_path;
use crate::syntax::{FUNCTION_KINDS, Language, ParsedFile, named_children};

use super::consts::{CLASS_HELPER_NAMES, COMPARISON_OPS, DECLARATION_SUFFIXES, HOC_WRAPPERS, JsxAttrs, USE_HOOK_RE};
pub fn is_eligible(parsed: &ParsedFile, languages: &[Language], skip_tests: bool) -> bool {
    if !languages.contains(&parsed.language) {
        return false;
    }
    if DECLARATION_SUFFIXES.iter().any(|suffix| parsed.path.ends_with(suffix)) {
        return false;
    }
    !(skip_tests && (parsed.is_test || is_test_path(&parsed.path)))
}

pub fn has_hook_token(parsed: &ParsedFile) -> bool {
    parsed.text.contains("use")
        && (!parsed.is_ascii() || USE_HOOK_RE.as_ref().is_some_and(|regex| regex.is_match(&parsed.text)))
}

pub fn is_hook_name(name: &str) -> bool {
    name.starts_with("use") && name.chars().count() > 3 && name.chars().nth(3).is_some_and(char::is_uppercase)
}

pub fn text_of<'a>(parsed: &'a ParsedFile, node: Option<Node<'_>>) -> &'a str {
    parsed.text_of(node).unwrap_or("")
}

pub fn callee_text<'a>(parsed: &'a ParsedFile, call: Node<'_>) -> Cow<'a, str> {
    parsed.compact_text(call.child_by_field_name("function"))
}

pub fn non_comment_children(node: Node<'_>) -> Vec<Node<'_>> {
    named_children(node)
        .into_iter()
        .filter(|child| child.kind() != "comment")
        .collect()
}

pub fn unwrap_parens(mut node: Option<Node<'_>>) -> Option<Node<'_>> {
    while let Some(current) = node {
        if current.kind() != "parenthesized_expression" || current.named_child_count() == 0 {
            return Some(current);
        }
        node = current.named_child(0);
    }
    None
}

pub fn enclosing_body_function(node: Node<'_>) -> Option<Node<'_>> {
    let mut child = node;
    let mut holder = node.parent();
    while let Some(current) = holder {
        if FUNCTION_KINDS.contains(&current.kind()) {
            return (current.child_by_field_name("body") == Some(child)).then_some(current);
        }
        child = current;
        holder = current.parent();
    }
    None
}
pub fn tag_name<'a>(parsed: &'a ParsedFile, element: Node<'_>) -> &'a str {
    named_children(element)
        .into_iter()
        .find(|child| child.kind() != "comment")
        .map(|child| parsed.node_text(child))
        .unwrap_or("")
}

pub fn has_spread_props(element: Node<'_>) -> bool {
    named_children(element).iter().any(|child| {
        child.kind() == "jsx_expression"
            && named_children(*child)
                .iter()
                .any(|inner| inner.kind() == "spread_element")
    })
}

fn attr_entry<'a, 'tree>(parsed: &'a ParsedFile, child: Node<'tree>) -> Option<(&'a str, Option<Node<'tree>>)> {
    let parts = non_comment_children(child);
    let name = parts.first().map(|node| parsed.node_text(*node)).unwrap_or("");
    (!name.is_empty()).then(|| (name, parts.get(1).copied()))
}

pub fn jsx_attributes<'a, 'tree>(parsed: &'a ParsedFile, element: Node<'tree>) -> JsxAttrs<'a, 'tree> {
    let mut attrs = JsxAttrs::default();
    for child in named_children(element) {
        if child.kind() == "jsx_attribute"
            && let Some((name, value)) = attr_entry(parsed, child)
        {
            attrs.insert(name, value);
        }
    }
    attrs
}

pub fn jsx_attr<'tree>(parsed: &ParsedFile, element: Node<'tree>, attr_name: &str) -> Option<Node<'tree>> {
    for child in named_children(element) {
        if child.kind() != "jsx_attribute" {
            continue;
        }
        if let Some((name, value)) = attr_entry(parsed, child)
            && name == attr_name
        {
            return value;
        }
    }
    None
}

pub fn is_static_template(node: Node<'_>) -> bool {
    named_children(node)
        .iter()
        .all(|child| child.kind() != "template_substitution")
}

fn comparison_context(parsed: &ParsedFile, parent: Node<'_>) -> bool {
    parent.kind() == "binary_expression"
        && parent
            .child_by_field_name("operator")
            .map(|operator| parsed.node_text(operator))
            .is_some_and(|operator| COMPARISON_OPS.contains(&operator))
}

fn ternary_condition(parent: Node<'_>, current: Node<'_>) -> bool {
    parent.kind() == "ternary_expression" && parent.child_by_field_name("condition") == Some(current)
}

fn class_name_attribute(parsed: &ParsedFile, parent: Node<'_>) -> bool {
    parent
        .named_child(0)
        .is_some_and(|name| parsed.node_text(name) == "className")
}

fn class_helper_call(parsed: &ParsedFile, parent: Node<'_>) -> bool {
    let callee = callee_text(parsed, parent);
    CLASS_HELPER_NAMES.contains(&callee.rsplit('.').next().unwrap_or(""))
}

pub fn in_class_context(parsed: &ParsedFile, node: Node<'_>, stop_kinds: &[&str]) -> bool {
    let mut current = node;
    let mut holder = node.parent();
    while let Some(parent) = holder {
        if stop_kinds.contains(&parent.kind())
            || comparison_context(parsed, parent)
            || ternary_condition(parent, current)
        {
            return false;
        }
        if parent.kind() == "jsx_attribute" {
            return class_name_attribute(parsed, parent);
        }
        if parent.kind() == "call_expression" {
            return class_helper_call(parsed, parent);
        }
        current = parent;
        holder = parent.parent();
    }
    false
}
fn hoc_call_node<'a>(parsed: &ParsedFile, holder: Node<'a>, arg: Node<'a>) -> Option<Node<'a>> {
    if holder.kind() != "arguments" {
        return None;
    }
    let call = holder.parent()?;
    if call.kind() != "call_expression" {
        return None;
    }
    let args = non_comment_children(holder);
    if args.first() != Some(&arg) {
        return None;
    }
    HOC_WRAPPERS
        .contains(&callee_text(parsed, call).as_ref())
        .then_some(call)
}

pub fn unwrap_hoc_holder<'a>(parsed: &ParsedFile, node: Node<'a>) -> Option<Node<'a>> {
    let mut current = node;
    let mut holder = node.parent();
    while let Some(found) = holder {
        if found.kind() == "parenthesized_expression" {
            current = found;
            holder = found.parent();
        } else if let Some(wrapped) = hoc_call_node(parsed, found, current) {
            current = wrapped;
            holder = wrapped.parent();
        } else {
            return Some(found);
        }
    }
    None
}
