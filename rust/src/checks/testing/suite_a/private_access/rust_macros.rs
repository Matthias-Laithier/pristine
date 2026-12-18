use super::super::in_rust_test_context;
use super::{RustAccess, rust_private_name, starts_with_mock_or_fake};
use crate::syntax::{ParsedFile, line_of, named_children};
use tree_sitter::Node;

fn receiver_start(tokens: &[Node<'_>], mut index: usize) -> usize {
    while index >= 2 && tokens[index - 1].kind() == "." {
        index -= 2;
    }
    index
}

fn nested_private(parsed: &ParsedFile, tokens: &[Node<'_>], receiver: usize) -> bool {
    receiver >= 2
        && tokens[receiver - 1].kind() == "."
        && parsed.text_of(Some(tokens[receiver])).is_some_and(rust_private_name)
}

fn token_access(parsed: &ParsedFile, tokens: &[Node<'_>], index: usize) -> Option<RustAccess> {
    if tokens.get(index)?.kind() != "." {
        return None;
    }
    let field = *tokens.get(index + 1)?;
    let receiver_index = index.checked_sub(1)?;
    let receiver = tokens[receiver_index];
    if !matches!(receiver.kind(), "identifier" | "self")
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
    let mut cursor = tree.walk();
    let tokens: Vec<Node<'_>> = tree.children(&mut cursor).collect();
    for (index, token) in tokens.iter().enumerate() {
        if token.kind() == "token_tree" {
            collect_tokens(parsed, *token, found);
        }
        if let Some(access) = token_access(parsed, &tokens, index) {
            found.push(access);
        }
    }
}

pub(super) fn accesses(parsed: &ParsedFile) -> Vec<RustAccess> {
    let trees: Vec<Node<'_>> = parsed
        .nodes_of(&["macro_invocation"])
        .into_iter()
        .filter(|node| in_rust_test_context(parsed, *node))
        .flat_map(named_children)
        .filter(|node| node.kind() == "token_tree")
        .collect();
    let mut found = Vec::new();
    trees
        .into_iter()
        .for_each(|tree| collect_tokens(parsed, tree, &mut found));
    found
}
