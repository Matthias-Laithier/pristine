use std::sync::LazyLock;

use tree_sitter::Node;

use super::attributes::{TEST_MACRO_NAMES, is_rust_cfg_test_attribute, is_rust_test_attribute};
use crate::syntax::fields::{child_by_field_id, field_ids};
use crate::syntax::{Language, ParsedFile, kind_id_for};

pub(super) const INNER_ATTR_CONTAINERS: &[&str] = &["source_file", "declaration_list", "block"];

pub(super) struct RustScopeKinds {
    pub(super) source_file: u16,
    pub(super) declaration_list: u16,
    pub(super) block: u16,
    pub(super) inner_attribute_item: u16,
    pub(super) attribute_item: u16,
    pub(super) attributes: u16,
    pub(super) function_item: u16,
    pub(super) macro_invocation: u16,
    pub(super) line_comment: u16,
    pub(super) block_comment: u16,
    pub(super) doc_comment: u16,
}

impl RustScopeKinds {
    pub(super) fn get() -> &'static Self {
        static KINDS: LazyLock<RustScopeKinds> = LazyLock::new(|| RustScopeKinds {
            source_file: kind_id_for(Language::Rust, "source_file"),
            declaration_list: kind_id_for(Language::Rust, "declaration_list"),
            block: kind_id_for(Language::Rust, "block"),
            inner_attribute_item: kind_id_for(Language::Rust, "inner_attribute_item"),
            attribute_item: kind_id_for(Language::Rust, "attribute_item"),
            attributes: kind_id_for(Language::Rust, "attributes"),
            function_item: kind_id_for(Language::Rust, "function_item"),
            macro_invocation: kind_id_for(Language::Rust, "macro_invocation"),
            line_comment: kind_id_for(Language::Rust, "line_comment"),
            block_comment: kind_id_for(Language::Rust, "block_comment"),
            doc_comment: kind_id_for(Language::Rust, "doc_comment"),
        });
        &KINDS
    }

    #[inline]
    pub(super) fn is_inner_container(&self, id: u16) -> bool {
        id == self.source_file || id == self.declaration_list || id == self.block
    }

    #[inline]
    pub(super) fn is_comment(&self, id: u16) -> bool {
        id == self.line_comment || id == self.block_comment || id == self.doc_comment
    }

    #[inline]
    pub(super) fn attr_matches(&self, item_kind: u16, text: &str) -> bool {
        if item_kind == self.function_item {
            is_rust_test_attribute(text)
        } else {
            is_rust_cfg_test_attribute(text)
        }
    }
}

pub(super) fn attributes_group_matches_id(
    parsed: &ParsedFile,
    kinds: &RustScopeKinds,
    item_kind: u16,
    group: Node<'_>,
) -> bool {
    leading_named_matches(group, |attr| {
        Some(kinds.attr_matches(item_kind, parsed.node_text(attr)))
    })
}

pub(super) fn is_comment_kind(kind: &str) -> bool {
    matches!(kind, "line_comment" | "block_comment" | "doc_comment")
}

fn leading_named_matches(node: Node<'_>, check: impl Fn(Node<'_>) -> Option<bool>) -> bool {
    let mut cursor = node.walk();
    if !cursor.goto_first_child() {
        return false;
    }
    loop {
        let child = cursor.node();
        let result = child.is_named().then(|| check(child));
        if matches!(result, Some(Some(true))) {
            return true;
        }
        if matches!(result, Some(None)) || !cursor.goto_next_sibling() {
            return false;
        }
    }
}

pub(super) fn has_inner_test_attribute(parsed: &ParsedFile, container: Node<'_>) -> bool {
    leading_named_matches(container, |child| match child.kind() {
        "inner_attribute_item" => Some(is_rust_cfg_test_attribute(parsed.node_text(child))),
        kind if is_comment_kind(kind) => Some(false),
        _ => None,
    })
}

pub(super) fn item_attr_matches(item_kind: &str, text: &str) -> bool {
    if item_kind == "function_item" {
        is_rust_test_attribute(text)
    } else {
        is_rust_cfg_test_attribute(text)
    }
}

fn attributes_group_has_test(parsed: &ParsedFile, item_kind: &str, group: Node<'_>) -> bool {
    leading_named_matches(group, |attr| Some(item_attr_matches(item_kind, parsed.node_text(attr))))
}

pub(super) fn has_child_test_attribute(parsed: &ParsedFile, item: Node<'_>) -> bool {
    let item_kind = item.kind();
    leading_named_matches(item, |child| match child.kind() {
        "attribute_item" => Some(item_attr_matches(item_kind, parsed.node_text(child))),
        "attributes" => Some(attributes_group_has_test(parsed, item_kind, child)),
        kind if is_comment_kind(kind) => Some(false),
        _ => None,
    })
}

pub(super) fn has_preceding_test_attribute(parsed: &ParsedFile, item: Node<'_>) -> bool {
    let item_kind = item.kind();
    let mut sibling = item.prev_named_sibling();
    while let Some(current) = sibling {
        let kind = current.kind();
        if kind == "attribute_item" && item_attr_matches(item_kind, parsed.node_text(current)) {
            return true;
        }
        if kind != "attribute_item" && !is_comment_kind(kind) {
            return false;
        }
        sibling = current.prev_named_sibling();
    }
    false
}

pub(super) fn is_test_macro_invocation(parsed: &ParsedFile, node: Node<'_>) -> bool {
    if node.kind() != "macro_invocation" {
        return false;
    }
    let Some(macro_node) = child_by_field_id(node, field_ids(Language::Rust).macro_field) else {
        return false;
    };
    let name = parsed.node_text(macro_node).trim();
    let last = name.rsplit("::").next().unwrap_or(name).trim();
    TEST_MACRO_NAMES.contains(&last)
}
