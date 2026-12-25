use super::{RustAccess, rust_private_name, starts_with_mock_or_fake};
use crate::syntax::{Language, ParsedFile, kind_name, line_of};
use tree_sitter::Node;

fn kind(node: Node<'_>) -> &'static str {
    kind_name(Language::Rust, node.kind_id())
}

fn receiver_start(tokens: &[Node<'_>], mut index: usize) -> usize {
    while index >= 2 && kind(tokens[index - 1]) == "." {
        index -= 2;
    }
    index
}

fn nested_private(parsed: &ParsedFile, tokens: &[Node<'_>], receiver: usize) -> bool {
    receiver >= 2
        && kind(tokens[receiver - 1]) == "."
        && parsed.text_of(Some(tokens[receiver])).is_some_and(rust_private_name)
}

fn token_access(parsed: &ParsedFile, tokens: &[Node<'_>], index: usize) -> Option<RustAccess> {
    if kind(*tokens.get(index)?) != "." {
        return None;
    }
    let field = *tokens.get(index + 1)?;
    let receiver_index = index.checked_sub(1)?;
    let receiver = tokens[receiver_index];
    if !matches!(kind(receiver), "identifier" | "self")
        || !parsed.text_of(Some(field)).is_some_and(rust_private_name)
        || nested_private(parsed, tokens, receiver_index)
    {
        return None;
    }
    let start = receiver_start(tokens, receiver_index);
    let head = parsed.node_text(tokens[start]);
    if head == "self" || starts_with_mock_or_fake(head) {
        return None;
    }
    let text = parsed
        .text
        .get(tokens[start].start_byte()..field.end_byte())?
        .to_string();
    Some((tokens[start].start_byte(), line_of(tokens[start]), text))
}

fn collect_tokens(parsed: &ParsedFile, tree: Node<'_>, found: &mut Vec<RustAccess>) {
    let text = parsed.node_text(tree);
    if !text.contains('.') || !text.contains('_') {
        return;
    }
    let mut cursor = tree.walk();
    let tokens: Vec<Node<'_>> = tree.children(&mut cursor).collect();
    for (index, token) in tokens.iter().enumerate() {
        if kind(*token) == "token_tree" {
            collect_tokens(parsed, *token, found);
        }
        if let Some(access) = token_access(parsed, &tokens, index) {
            found.push(access);
        }
    }
}

pub(super) fn collect_macro_accesses(parsed: &ParsedFile, invocation: Node<'_>, found: &mut Vec<RustAccess>) {
    let text = parsed.node_text(invocation);
    if !text.contains('.') || !text.contains('_') {
        return;
    }
    let mut cursor = invocation.walk();
    for child in invocation.named_children(&mut cursor) {
        if kind(child) == "token_tree" {
            collect_tokens(parsed, child, found);
        }
    }
}
