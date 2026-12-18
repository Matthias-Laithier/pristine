use tree_sitter::Node;

use crate::syntax::ParsedFile;

pub(super) const TEST_ATTRIBUTES: &[&str] = &["test", "tokio::test", "async_std::test", "rstest"];

pub(super) fn attributes(item: Node<'_>) -> Vec<Node<'_>> {
    let mut attributes = Vec::new();
    let mut current = item.prev_named_sibling();
    while let Some(sibling) = current {
        match sibling.kind() {
            "attribute_item" => attributes.push(sibling),
            "line_comment" | "block_comment" => {}
            _ => break,
        }
        current = sibling.prev_named_sibling();
    }
    attributes
}

pub(super) fn attribute_name<'a>(parsed: &'a ParsedFile, attribute: Node<'_>) -> &'a str {
    attribute
        .named_child(0)
        .and_then(|attribute| attribute.named_child(0))
        .map(|name| parsed.node_text(name))
        .unwrap_or("")
}

pub(super) fn has_attribute(parsed: &ParsedFile, item: Node<'_>, names: &[&str]) -> bool {
    attributes(item)
        .into_iter()
        .any(|attribute| names.contains(&attribute_name(parsed, attribute)))
}

pub(super) fn test_functions(parsed: &ParsedFile) -> Vec<Node<'_>> {
    parsed
        .nodes_of(&["function_item"])
        .into_iter()
        .filter(|function| has_attribute(parsed, *function, TEST_ATTRIBUTES))
        .collect()
}
