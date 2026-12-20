use tree_sitter::Node;

use crate::syntax::ParsedFile;
use crate::syntax::rust_test_scope::is_rust_test_fn_attribute;

pub(crate) fn attributes(item: Node<'_>) -> Vec<Node<'_>> {
    let mut attributes = Vec::new();
    let mut current = item.prev_named_sibling();
    while let Some(sibling) = current {
        match sibling.kind() {
            "attribute_item" => attributes.push(sibling),
            "line_comment" | "block_comment" | "doc_comment" => {}
            _ => break,
        }
        current = sibling.prev_named_sibling();
    }
    attributes
}

pub(crate) fn attribute_name<'a>(parsed: &'a ParsedFile, attribute: Node<'_>) -> &'a str {
    attribute
        .named_child(0)
        .and_then(|attribute| attribute.named_child(0))
        .map(|name| parsed.node_text(name))
        .unwrap_or("")
}

pub(crate) fn any_attribute(item: Node<'_>, mut predicate: impl FnMut(Node<'_>) -> bool) -> bool {
    let mut current = item.prev_named_sibling();
    while let Some(sibling) = current {
        let kind = sibling.kind();
        if kind == "attribute_item" && predicate(sibling) {
            return true;
        }
        if !matches!(
            kind,
            "attribute_item" | "line_comment" | "block_comment" | "doc_comment"
        ) {
            break;
        }
        current = sibling.prev_named_sibling();
    }
    false
}

pub(crate) fn has_attribute(parsed: &ParsedFile, item: Node<'_>, names: &[&str]) -> bool {
    any_attribute(item, |attribute| names.contains(&attribute_name(parsed, attribute)))
}

pub(crate) fn is_test_function(parsed: &ParsedFile, function: Node<'_>) -> bool {
    any_attribute(function, |attribute| {
        is_rust_test_fn_attribute(parsed.node_text(attribute))
    })
}
