use tree_sitter::Node;

use crate::syntax::{ParsedFile, named_children};

use super::rust_bindings::{call_arguments, is_comment, lookup_lexical};
use super::rust_literals::decode_rust_literal;
use super::{MAX_DEPTH, MAX_STRING_LENGTH};

fn decode_concat_macro(parsed: &ParsedFile, node: Node<'_>) -> Option<String> {
    let macro_name = parsed.node_text(node.child_by_field_name("macro")?);
    if macro_name != "concat" && !macro_name.ends_with("::concat") {
        return None;
    }
    let tree = named_children(node)
        .into_iter()
        .find(|child| child.kind() == "token_tree")?;
    let mut joined = String::new();
    for child in named_children(tree)
        .into_iter()
        .filter(|child| !is_comment(child.kind()))
    {
        let piece = decode_rust_literal(child.kind(), parsed.node_text(child))?;
        if joined.chars().count() + piece.chars().count() > MAX_STRING_LENGTH {
            return None;
        }
        joined.push_str(&piece);
    }
    Some(joined)
}

fn resolve_method_string(parsed: &ParsedFile, call: Node<'_>, depth: usize) -> Option<String> {
    if !call_arguments(call).is_empty() {
        return None;
    }
    let function = call
        .child_by_field_name("function")
        .filter(|node| node.kind() == "field_expression")?;
    let method = parsed.node_text(function.child_by_field_name("field")?);
    let receiver = resolve_static_string(parsed, function.child_by_field_name("value"), depth + 1)?;
    match method {
        "trim" => Some(receiver.trim().to_string()),
        "trim_start" => Some(receiver.trim_start().to_string()),
        "trim_end" => Some(receiver.trim_end().to_string()),
        "as_bytes" => Some(receiver),
        _ => None,
    }
}

pub(super) fn resolve_static_string(parsed: &ParsedFile, node: Option<Node<'_>>, depth: usize) -> Option<String> {
    let node = node.filter(|_| depth < MAX_DEPTH)?;
    match node.kind() {
        "string_literal" | "raw_string_literal" | "char_literal" => {
            decode_rust_literal(node.kind(), parsed.node_text(node))
        }
        "parenthesized_expression" if node.named_child_count() == 1 => {
            resolve_static_string(parsed, node.named_child(0), depth + 1)
        }
        "reference_expression" => resolve_static_string(parsed, node.child_by_field_name("value"), depth + 1),
        "identifier" => resolve_static_string(parsed, lookup_lexical(parsed, node), depth + 1),
        "macro_invocation" => decode_concat_macro(parsed, node),
        "call_expression" => resolve_method_string(parsed, node, depth),
        _ => None,
    }
}
