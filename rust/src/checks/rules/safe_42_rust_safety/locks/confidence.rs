use tree_sitter::Node;

use crate::syntax::{ParsedFile, named_children};

const GUARD_COMBINATORS: &[&str] = &[
    "unwrap",
    "expect",
    "unwrap_or_else",
    "map_err",
    "ok",
    "context",
    "with_context",
    "inspect_err",
    "or_else",
];

const LOCK_TOKENS: &[&str] = &["lock", "mutex", "rwlock", "rw", "guard"];

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum LockConfidence {
    High,
    NeedsProvenUse,
}

pub(super) fn lock_guard_confidence(
    parsed: &ParsedFile,
    binding_node: Node<'_>,
    value: Node<'_>,
    binding: &str,
) -> Option<LockConfidence> {
    match value.kind() {
        "try_expression" | "parenthesized_expression" => value
            .named_child(0)
            .and_then(|inner| lock_guard_confidence(parsed, binding_node, inner, binding)),
        "call_expression" => call_lock_confidence(parsed, binding_node, value, binding),
        _ => None,
    }
}

fn call_lock_confidence(
    parsed: &ParsedFile,
    binding_node: Node<'_>,
    call: Node<'_>,
    binding: &str,
) -> Option<LockConfidence> {
    let function = call
        .child_by_field_name("function")
        .filter(|node| node.kind() == "field_expression")?;
    let field = parsed.node_text(function.child_by_field_name("field")?);
    let receiver = function.child_by_field_name("value")?;
    let zero_args = call
        .child_by_field_name("arguments")
        .is_some_and(|arguments| argument_count(arguments) == 0);
    match field {
        "lock" | "try_lock" if zero_args => Some(LockConfidence::High),
        "read" | "write" | "try_read" | "try_write" if zero_args => {
            if has_lock_evidence(parsed, binding_node, receiver, binding) {
                Some(LockConfidence::High)
            } else {
                Some(LockConfidence::NeedsProvenUse)
            }
        }
        method if GUARD_COMBINATORS.contains(&method) => lock_guard_confidence(parsed, binding_node, receiver, binding),
        _ => None,
    }
}

fn argument_count(arguments: Node<'_>) -> usize {
    if arguments.named_child_count() == 0 {
        return 0;
    }
    let mut cursor = arguments.walk();
    arguments
        .named_children(&mut cursor)
        .filter(|child| !matches!(child.kind(), "line_comment" | "block_comment"))
        .count()
}

fn has_lock_evidence(parsed: &ParsedFile, binding_node: Node<'_>, receiver: Node<'_>, binding: &str) -> bool {
    looks_like_lock_name(parsed.node_text(receiver))
        || looks_like_lock_name(binding)
        || binding_node
            .child_by_field_name("type")
            .is_some_and(|ty| looks_like_lock_name(parsed.node_text(ty)))
        || receiver_param_has_lock_type(parsed, binding_node, receiver)
}

fn receiver_param_has_lock_type(parsed: &ParsedFile, binding_node: Node<'_>, receiver: Node<'_>) -> bool {
    if receiver.kind() != "identifier" {
        return false;
    }
    let receiver_name = parsed.node_text(receiver);
    let Some(params) = enclosing_function_params(binding_node) else {
        return false;
    };
    named_children(params).into_iter().any(|param| {
        param.kind() == "parameter"
            && param
                .child_by_field_name("pattern")
                .is_some_and(|pat| parsed.node_text(pat) == receiver_name)
            && param
                .child_by_field_name("type")
                .is_some_and(|ty| looks_like_lock_name(parsed.node_text(ty)))
    })
}

fn enclosing_function_params(mut node: Node<'_>) -> Option<Node<'_>> {
    while let Some(parent) = node.parent() {
        if parent.kind() == "function_item" {
            return parent.child_by_field_name("parameters");
        }
        node = parent;
    }
    None
}

fn looks_like_lock_name(text: &str) -> bool {
    word_tokens(text)
        .into_iter()
        .any(|token| LOCK_TOKENS.contains(&token.as_str()))
}

fn word_tokens(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut prev_lower_or_digit = false;
    for ch in text.chars() {
        if !ch.is_ascii_alphanumeric() {
            flush_token(&mut tokens, &mut current);
            prev_lower_or_digit = false;
            continue;
        }
        if ch.is_ascii_uppercase() && prev_lower_or_digit {
            flush_token(&mut tokens, &mut current);
        }
        prev_lower_or_digit = ch.is_ascii_lowercase() || ch.is_ascii_digit();
        current.push(ch.to_ascii_lowercase());
    }
    flush_token(&mut tokens, &mut current);
    tokens
}

fn flush_token(tokens: &mut Vec<String>, current: &mut String) {
    if !current.is_empty() {
        tokens.push(std::mem::take(current));
    }
}
