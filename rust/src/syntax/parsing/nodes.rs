use std::borrow::Cow;

use tree_sitter::Node;

use super::MODULE_WRAPPER_FIELDS;
use crate::syntax::{
    ASYNC_KINDS, COMMENT_KINDS, CommentText, DOCSTRING_CONTAINERS, FUNCTION_KINDS, Language, ParsedFile, line_of,
    named_children, named_subtree, node_text,
};

pub const MODULE_EXPRESSION_KIND: &str = "expression_statement";
pub const ASYNC_KEYWORD: &str = "async";
pub const JSX_KINDS: &[&str] = &["jsx_element", "jsx_self_closing_element", "jsx_fragment"];

const ASYNC_SCAN_LIMIT: u32 = 3;
const FUNCTION_MODIFIERS_KIND: &str = "function_modifiers";

pub fn subtree_nodes<'a>(source: Node<'a>) -> Vec<Node<'a>> {
    named_subtree(source)
}

pub fn all_nodes(source: &ParsedFile) -> Vec<Node<'_>> {
    source.all_named_nodes()
}

pub fn typed_nodes<'a>(source: &'a ParsedFile, kinds: &[&str]) -> Vec<Node<'a>> {
    source.nodes_of(kinds)
}

pub fn typed_subtree_nodes<'a>(source: Node<'a>, kinds: &[&str]) -> Vec<Node<'a>> {
    subtree_nodes(source)
        .into_iter()
        .filter(|node| kinds.contains(&node.kind()))
        .collect()
}

pub fn unwrapped(mut node: Node<'_>) -> Node<'_> {
    loop {
        let field = MODULE_WRAPPER_FIELDS
            .iter()
            .find(|(kind, _)| *kind == node.kind())
            .map(|(_, field)| *field);
        let Some(inner) = field.and_then(|field| node.child_by_field_name(field)) else {
            return node;
        };
        node = inner;
    }
}

pub fn module_statements<'a>(root: Node<'a>) -> Vec<Node<'a>> {
    let mut statements = Vec::new();
    for raw in named_children(root) {
        let statement = unwrapped(raw);
        if statement.kind() == MODULE_EXPRESSION_KIND {
            statements.extend(named_children(statement));
        } else {
            statements.push(statement);
        }
    }
    statements
}

pub fn top_level_statements(source: &ParsedFile) -> Vec<Node<'_>> {
    module_statements(source.root())
}

pub fn compact_str(text: &str) -> Cow<'_, str> {
    if text.bytes().any(|byte| matches!(byte, b' ' | b'\n' | b'\t' | b'\r')) {
        Cow::Owned(text.split_whitespace().collect())
    } else {
        Cow::Borrowed(text)
    }
}

pub fn compact_text<'a>(text: &'a str, node: Option<Node<'_>>) -> Cow<'a, str> {
    compact_str(node.map(|found| node_text(text, found)).unwrap_or(""))
}

fn contains_async_modifier(modifiers: Node<'_>) -> bool {
    (0..modifiers.child_count()).any(|index| {
        modifiers
            .child(index)
            .is_some_and(|child| child.kind() == ASYNC_KEYWORD)
    })
}

fn has_async_keyword(child: Node<'_>) -> bool {
    child.kind() == ASYNC_KEYWORD || (child.kind() == FUNCTION_MODIFIERS_KIND && contains_async_modifier(child))
}

pub fn is_async(node: Node<'_>) -> bool {
    ASYNC_KINDS.contains(&node.kind())
        && (0..node.child_count().min(ASYNC_SCAN_LIMIT)).any(|index| node.child(index).is_some_and(has_async_keyword))
}

fn first_expression(container: Node<'_>) -> Option<Node<'_>> {
    let first = container.named_child(0)?;
    if first.kind() != MODULE_EXPRESSION_KIND {
        return Some(first);
    }
    if first.named_child_count() != 1 {
        return None;
    }
    first.named_child(0)
}

fn docstring_container(node: Node<'_>) -> Option<Node<'_>> {
    if !matches!(node.kind(), "docstring" | "string") {
        return None;
    }
    let parent = node.parent()?;
    let container = if parent.kind() == MODULE_EXPRESSION_KIND {
        parent.parent()?
    } else {
        parent
    };
    if !DOCSTRING_CONTAINERS.contains(&container.kind()) {
        return None;
    }
    (first_expression(container) == Some(node)).then_some(container)
}

pub fn is_first_docstring(node: Node<'_>) -> bool {
    docstring_container(node).is_some()
}

pub fn is_docstring(node: Node<'_>) -> bool {
    docstring_container(node).is_some()
}

pub fn owned_nodes<'a>(scope: Node<'a>, stop_kinds: &[&str]) -> Vec<Node<'a>> {
    let mut pending = named_children(scope);
    pending.reverse();
    let mut output = Vec::new();
    while let Some(node) = pending.pop() {
        if stop_kinds.contains(&node.kind()) {
            continue;
        }
        output.push(node);
        pending.extend(named_children(node).into_iter().rev());
    }
    output
}

pub fn returns_jsx(function: Node<'_>) -> bool {
    let Some(body) = function.child_by_field_name("body") else {
        return false;
    };
    let mut pending = vec![body];
    while let Some(current) = pending.pop() {
        if JSX_KINDS.contains(&current.kind()) {
            return true;
        }
        if (current == body || !FUNCTION_KINDS.contains(&current.kind())) && current.named_child_count() > 0 {
            pending.extend(named_children(current));
        }
    }
    false
}

fn docstring_comments(parsed: &ParsedFile) -> Vec<CommentText> {
    if parsed.language != Language::Python {
        return Vec::new();
    }
    parsed
        .nodes_of(DOCSTRING_CONTAINERS)
        .into_iter()
        .filter_map(|container| first_expression(container).filter(|node| is_docstring(*node)))
        .map(|candidate| CommentText {
            line: line_of(candidate),
            text: parsed.node_text(candidate).to_string(),
            is_documentation: true,
        })
        .collect()
}

pub fn comments(parsed: &ParsedFile) -> Vec<CommentText> {
    let mut items: Vec<CommentText> = parsed
        .nodes_of(COMMENT_KINDS)
        .into_iter()
        .map(|node| super::comment_text(&parsed.text, node))
        .collect();
    items.extend(docstring_comments(parsed));
    if items.len() > 1 {
        items.sort_by_key(|comment| comment.line);
    }
    items
}
