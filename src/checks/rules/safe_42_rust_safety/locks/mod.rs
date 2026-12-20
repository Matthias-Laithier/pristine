mod confidence;
mod ownership;
mod release;
mod usage;

use tree_sitter::Node;

use self::confidence::{LockConfidence, lock_guard_confidence};
use self::ownership::binding_identifier;
use self::release::owners_at_await;
use self::usage::has_proven_use_after_await;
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
    let Some((name, block, confidence)) = lock_binding_context(parsed, binding) else {
        return false;
    };
    let nodes = owned_nodes(block, LOCK_SCOPE_STOPS);
    let shadow_byte = first_shadow_byte(parsed, block, binding.end_byte(), name);
    if is_binding_awaited(parsed, &nodes, binding.end_byte(), shadow_byte, name) {
        return false;
    }
    nodes
        .iter()
        .copied()
        .filter(|node| node.kind() == "await_expression" && node.start_byte() > binding.end_byte())
        .any(|await_node| {
            let Some(owners) = owners_at_await(parsed, block, binding.end_byte(), await_node, name) else {
                return false;
            };
            confidence == LockConfidence::High
                || has_proven_use_after_await(parsed, &nodes, await_node, shadow_byte, &owners)
        })
}

fn lock_binding_context<'a>(parsed: &'a ParsedFile, binding: Node<'a>) -> Option<(&'a str, Node<'a>, LockConfidence)> {
    let name = binding_identifier(parsed, binding)?;
    let value = binding.child_by_field_name("value")?;
    let confidence = lock_guard_confidence(parsed, binding, value, name)?;
    let block = binding.parent().filter(|parent| parent.kind() == "block")?;
    if !is_async_scope(parsed, block) {
        return None;
    }
    Some((name, block, confidence))
}

fn is_async_scope(parsed: &ParsedFile, node: Node<'_>) -> bool {
    let mut current = node;
    while let Some(parent) = current.parent() {
        match parent.kind() {
            "function_item" => return has_modifier(parsed, parent, "async"),
            "async_block" => return true,
            "closure_expression" => return is_async_closure(parsed, parent),
            "function_signature_item" | "mod_item" | "source_file" => return false,
            _ => current = parent,
        }
    }
    false
}

fn is_async_closure(parsed: &ParsedFile, closure: Node<'_>) -> bool {
    let body_start = closure
        .child_by_field_name("body")
        .map_or(usize::MAX, |body| body.start_byte());
    let mut cursor = closure.walk();
    closure
        .children(&mut cursor)
        .take_while(|child| child.start_byte() < body_start)
        .any(|child| child.kind() == "async" || parsed.node_text(child) == "async")
}

fn has_modifier(parsed: &ParsedFile, item: Node<'_>, token: &str) -> bool {
    named_children(item)
        .into_iter()
        .filter(|child| child.kind() == "function_modifiers")
        .any(|modifiers| parsed.node_text(modifiers).split_whitespace().any(|part| part == token))
}

fn first_shadow_byte(parsed: &ParsedFile, block: Node<'_>, after_byte: usize, binding: &str) -> Option<usize> {
    named_children(block)
        .into_iter()
        .filter(|child| child.kind() == "let_declaration" && child.start_byte() > after_byte)
        .find(|child| binding_identifier(parsed, *child) == Some(binding))
        .map(|child| child.start_byte())
}

fn is_binding_awaited(
    parsed: &ParsedFile,
    nodes: &[Node<'_>],
    after_byte: usize,
    shadow_byte: Option<usize>,
    binding: &str,
) -> bool {
    nodes.iter().copied().any(|node| {
        node.kind() == "await_expression"
            && node.start_byte() > after_byte
            && shadow_byte.is_none_or(|limit| node.start_byte() < limit)
            && node
                .named_child(0)
                .is_some_and(|inner| inner.kind() == "identifier" && parsed.node_text(inner) == binding)
    })
}
