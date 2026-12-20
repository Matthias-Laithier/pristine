use tree_sitter::Node;

use super::super::common::{base_name, expression_head, tail, warning};
use crate::reports::findings::Finding;
use crate::syntax::parsing::{is_async, is_docstring, line_of};
use crate::syntax::{NESTED_SCOPE_KINDS, ParsedFile, named_children};

const CHECK_ID: &str = "SAFE-40";
const EXEMPT_DECORATORS: &[&str] = &["abstractmethod", "overload", "override"];
const EXEMPT_ATTR_DECORATORS: &[&str] = &["exception_handler", "middleware", "defn", "run"];
const ASYNC_DUNDERS: &[&str] = &["__aenter__", "__aexit__", "__aiter__", "__anext__"];

fn exempt_decorator(parsed: &ParsedFile, decorator: Node<'_>) -> bool {
    let Some(expression) = decorator.named_child(0).filter(|_| decorator.kind() == "decorator") else {
        return false;
    };
    let raw = expression_head(parsed, expression);
    let name = tail(raw.as_ref());
    EXEMPT_DECORATORS.contains(&name)
        || (raw.as_ref().rsplit_once('.').is_some_and(|(head, _)| !head.is_empty())
            && EXEMPT_ATTR_DECORATORS.contains(&name))
}

fn has_exempt_decorator(parsed: &ParsedFile, function: Node<'_>) -> bool {
    let Some(parent) = function
        .parent()
        .filter(|parent| parent.kind() == "decorated_definition")
    else {
        return false;
    };
    named_children(parent)
        .into_iter()
        .any(|child| exempt_decorator(parsed, child))
}

fn in_exempt_class(parsed: &ParsedFile, function: Node<'_>) -> bool {
    let definition = function
        .parent()
        .filter(|parent| parent.kind() == "decorated_definition")
        .unwrap_or(function);
    let Some(owner) = definition
        .parent()
        .filter(|parent| parent.kind() == "block")
        .and_then(|body| body.parent())
        .filter(|owner| owner.kind() == "class_definition")
    else {
        return false;
    };
    let Some(bases) = owner.child_by_field_name("superclasses") else {
        return false;
    };
    named_children(bases)
        .into_iter()
        .any(|child| child.kind() != "keyword_argument" && base_name(parsed, child) != "object")
}

fn is_stub_statement(parsed: &ParsedFile, statement: Node<'_>) -> bool {
    let single = statement.named_child_count() == 1;
    let ellipsis = single && statement.named_child(0).is_some_and(|child| child.kind() == "ellipsis");
    let not_implemented = single
        && statement
            .named_child(0)
            .is_some_and(|raised| tail(expression_head(parsed, raised).as_ref()) == "NotImplementedError");
    match statement.kind() {
        "pass_statement" => true,
        "expression_statement" => ellipsis,
        "raise_statement" => not_implemented,
        _ => false,
    }
}

fn is_stub_body(parsed: &ParsedFile, body: Node<'_>) -> bool {
    named_children(body)
        .into_iter()
        .filter(|child| {
            let docstring = is_docstring(*child)
                || (child.kind() == "expression_statement"
                    && child.named_child_count() == 1
                    && child.named_child(0).is_some_and(is_docstring));
            child.kind() != "comment" && !docstring
        })
        .all(|statement| is_stub_statement(parsed, statement))
}

fn is_async_operation(node: Node<'_>) -> bool {
    matches!(node.kind(), "await" | "yield")
        || is_async(node)
        || (node.kind() == "for_in_clause"
            && node.child_count() > 0
            && node.child(0).is_some_and(|child| child.kind() == "async"))
}

fn has_async_operation(body: Node<'_>) -> bool {
    let mut stack = vec![body];
    while let Some(node) = stack.pop() {
        if node.id() != body.id() && NESTED_SCOPE_KINDS.contains(&node.kind()) {
            continue;
        }
        if node.id() != body.id() && is_async_operation(node) {
            return true;
        }
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            stack.push(child);
        }
    }
    false
}

pub(in super::super) fn cargo_cult_async_findings(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.is_test || !parsed.text.contains("async") {
        return Vec::new();
    }
    parsed
        .nodes_of(&["function_definition"])
        .into_iter()
        .filter(|function| is_async(*function))
        .filter_map(|function| {
            let body = function.child_by_field_name("body")?;
            let cargo_cult = !ASYNC_DUNDERS.contains(&parsed.function_name(function))
                && !has_exempt_decorator(parsed, function)
                && !in_exempt_class(parsed, function)
                && !is_stub_body(parsed, body)
                && !has_async_operation(body);
            cargo_cult.then(|| {
                let name = parsed.function_name(function);
                let message = format!(
                    "async function '{name}' contains no await, async for, async with, or yield; define it as a regular function"
                );
                warning(parsed, CHECK_ID, line_of(function), message)
            })
        })
        .collect()
}
