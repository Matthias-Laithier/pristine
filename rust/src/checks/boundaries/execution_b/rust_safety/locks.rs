use tree_sitter::Node;

use crate::syntax::parsing::owned_nodes;
use crate::syntax::{ParsedFile, named_children};

pub(super) const LOCK_AWAIT: &str =
    "a lock guard is held across `.await`; drop it before awaiting (or use an async lock)";

const LOCK_SCOPE_STOPS: &[&str] = &[
    "function_item",
    "closure_expression",
    "async_block",
    "impl_item",
    "mod_item",
];

pub(super) fn lock_across_await(parsed: &ParsedFile, binding: Node<'_>) -> bool {
    let Some(pattern) = binding
        .child_by_field_name("pattern")
        .filter(|node| node.kind() == "identifier")
    else {
        return false;
    };
    let Some(value) = binding.child_by_field_name("value") else {
        return false;
    };
    let Some(block) = binding.parent().filter(|parent| parent.kind() == "block") else {
        return false;
    };
    if !is_async_scope(parsed, binding) || !is_lock_guard_call(parsed, value) {
        return false;
    }
    let nodes = owned_nodes(block, LOCK_SCOPE_STOPS);
    let after = |node: Node<'_>| node.start_byte() > binding.end_byte();
    let awaited = nodes
        .iter()
        .find(|node| node.kind() == "await_expression" && after(**node));
    let released = nodes
        .iter()
        .find(|node| after(**node) && is_drop_call(parsed, **node, parsed.node_text(pattern)));
    matches!((awaited, released), (Some(awaited), Some(released)) if awaited.start_byte() < released.start_byte())
}

fn is_async_scope(parsed: &ParsedFile, node: Node<'_>) -> bool {
    let mut current = node;
    while let Some(parent) = current.parent() {
        match parent.kind() {
            "function_item" => return has_modifier(parsed, parent, "async"),
            "async_block" => return true,
            "closure_expression" | "function_signature_item" | "mod_item" | "source_file" => return false,
            _ => current = parent,
        }
    }
    false
}

fn has_modifier(parsed: &ParsedFile, item: Node<'_>, token: &str) -> bool {
    named_children(item)
        .into_iter()
        .filter(|child| child.kind() == "function_modifiers")
        .any(|modifiers| parsed.node_text(modifiers).split_whitespace().any(|part| part == token))
}

fn is_lock_guard_call(parsed: &ParsedFile, value: Node<'_>) -> bool {
    let Some(function) = value
        .child_by_field_name("function")
        .filter(|node| node.kind() == "field_expression")
    else {
        return false;
    };
    match function
        .child_by_field_name("field")
        .map(|field| parsed.node_text(field))
    {
        Some("lock" | "read" | "write") => value
            .child_by_field_name("arguments")
            .is_some_and(|arguments| arguments.named_child_count() == 0),
        Some("unwrap" | "expect") => function
            .child_by_field_name("value")
            .is_some_and(|inner| is_lock_guard_call(parsed, inner)),
        _ => false,
    }
}

fn is_drop_call(parsed: &ParsedFile, node: Node<'_>, binding: &str) -> bool {
    let Some(arguments) = node.child_by_field_name("arguments") else {
        return false;
    };
    node.child_by_field_name("function")
        .is_some_and(|function| parsed.node_text(function) == "drop")
        && arguments.named_child_count() == 1
        && arguments
            .named_child(0)
            .is_some_and(|argument| parsed.node_text(argument) == binding)
}
