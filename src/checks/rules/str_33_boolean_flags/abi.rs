use tree_sitter::Node;

use crate::syntax::{ParsedFile, named_children};

const ABI_ATTR_NAMES: &[&str] = &[
    "pyfunction",
    "pymethods",
    "no_mangle",
    "export_name",
    "wasm_bindgen",
    "napi",
    "jni_fn",
];
const ATTRIBUTE_KINDS: &[&str] = &["attributes", "attribute_item", "inner_attribute_item"];
const COMMENT_KINDS: &[&str] = &["line_comment", "block_comment"];

pub(super) fn is_externally_constrained_fn(parsed: &ParsedFile, func: Node<'_>) -> bool {
    has_extern_modifier(parsed, func) || has_abi_attribute(parsed, func) || in_constrained_container(parsed, func)
}

fn has_extern_modifier(parsed: &ParsedFile, func: Node<'_>) -> bool {
    named_children(func)
        .into_iter()
        .filter(|child| child.kind() == "function_modifiers")
        .any(|modifiers| parsed.node_text(modifiers).contains("extern"))
}

fn in_constrained_container(parsed: &ParsedFile, node: Node<'_>) -> bool {
    let mut current = node.parent();
    while let Some(parent) = current {
        match parent.kind() {
            "foreign_mod_item" => return true,
            "impl_item" => {
                return parent.child_by_field_name("trait").is_some() || has_abi_attribute(parsed, parent);
            }
            _ => current = parent.parent(),
        }
    }
    false
}

fn has_abi_attribute(parsed: &ParsedFile, item: Node<'_>) -> bool {
    let mut sibling = item.prev_sibling();
    while let Some(node) = sibling {
        if ATTRIBUTE_KINDS.contains(&node.kind()) && is_abi_attribute_text(parsed.node_text(node)) {
            return true;
        }
        if !ATTRIBUTE_KINDS.contains(&node.kind()) && !COMMENT_KINDS.contains(&node.kind()) {
            return false;
        }
        sibling = node.prev_sibling();
    }
    false
}

fn is_abi_attribute_text(text: &str) -> bool {
    let compact: String = text.chars().filter(|ch| !ch.is_whitespace()).collect();
    let Some(inner) = compact
        .strip_prefix("#![")
        .or_else(|| compact.strip_prefix("#["))
        .and_then(|rest| rest.strip_suffix(']'))
    else {
        return false;
    };
    let inner = inner
        .strip_prefix("unsafe(")
        .and_then(|rest| rest.strip_suffix(')'))
        .unwrap_or(inner);
    let head = inner.split(['(', '=']).next().unwrap_or(inner);
    let tail = head.rsplit("::").next().unwrap_or(head);
    ABI_ATTR_NAMES.contains(&tail)
}
