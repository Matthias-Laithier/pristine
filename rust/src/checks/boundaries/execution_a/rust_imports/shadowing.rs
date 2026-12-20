use memchr::memmem;
use tree_sitter::Node;

use super::patterns::{
    let_condition_binds, match_arm_binds, node_within, parameters_bind, pattern_binds, scoped_arm_binds,
};
use crate::syntax::ParsedFile;

fn item_matches(parsed: &ParsedFile, child: Node<'_>, name: &str, type_or_module: bool) -> bool {
    let kind_ok = if type_or_module {
        matches!(
            child.kind(),
            "struct_item" | "enum_item" | "type_item" | "mod_item" | "trait_item"
        )
    } else {
        matches!(
            child.kind(),
            "function_item" | "const_item" | "static_item" | "struct_item"
        )
    };
    kind_ok
        && child
            .child_by_field_name("name")
            .is_some_and(|item_name| parsed.node_text(item_name).trim_start_matches("r#") == name)
}

fn container_item_shadows(parsed: &ParsedFile, container: Node<'_>, name: &str, type_or_module: bool) -> bool {
    let mut cursor = container.walk();
    container
        .named_children(&mut cursor)
        .any(|child| item_matches(parsed, child, name, type_or_module))
}

fn block_child_shadows(
    parsed: &ParsedFile,
    child: Node<'_>,
    target: Node<'_>,
    name: &str,
    type_or_module: bool,
) -> bool {
    if !type_or_module && child.kind() == "let_declaration" && child.end_byte() <= target.start_byte() {
        return child
            .child_by_field_name("pattern")
            .is_some_and(|pattern| pattern_binds(parsed, pattern, name));
    }
    item_matches(parsed, child, name, type_or_module)
}

fn block_shadows(parsed: &ParsedFile, block: Node<'_>, target: Node<'_>, name: &str, type_or_module: bool) -> bool {
    let mut cursor = block.walk();
    block
        .named_children(&mut cursor)
        .any(|child| block_child_shadows(parsed, child, target, name, type_or_module))
}

fn value_ancestor_shadows(parsed: &ParsedFile, ancestor: Node<'_>, target: Node<'_>, name: &str) -> bool {
    match ancestor.kind() {
        "function_item" | "closure_expression" => ancestor
            .child_by_field_name("parameters")
            .is_some_and(|params| parameters_bind(parsed, params, name)),
        "for_expression" => scoped_arm_binds(parsed, ancestor, target, "body", name),
        "match_arm" => match_arm_binds(parsed, ancestor, target, name),
        "if_expression" | "while_expression" => let_condition_binds(parsed, ancestor, target, name),
        _ => false,
    }
}

fn ancestor_shadows(
    parsed: &ParsedFile,
    ancestor: Node<'_>,
    parent: Option<Node<'_>>,
    target: Node<'_>,
    name: &str,
    type_or_module: bool,
) -> Option<bool> {
    match ancestor.kind() {
        "block" if block_shadows(parsed, ancestor, target, name, type_or_module) => Some(true),
        "declaration_list" if parent.is_some_and(|node| node.kind() == "mod_item") => {
            Some(container_item_shadows(parsed, ancestor, name, type_or_module))
        }
        "source_file" => Some(container_item_shadows(parsed, ancestor, name, type_or_module)),
        _ if !type_or_module && value_ancestor_shadows(parsed, ancestor, target, name) => Some(true),
        _ => None,
    }
}

fn appears_outside(parsed: &ParsedFile, node: Node<'_>, name: &str) -> bool {
    let needle = name.as_bytes();
    if needle.is_empty() {
        return true;
    }
    let bytes = parsed.bytes();
    let start = node.start_byte().min(bytes.len());
    let end = node.end_byte().min(bytes.len());
    memmem::find(&bytes[..start], needle).is_some() || memmem::find(&bytes[end..], needle).is_some()
}

pub fn is_shadowed(parsed: &ParsedFile, node: Node<'_>, name: &str, type_or_module: bool) -> bool {
    if !appears_outside(parsed, node, name) {
        return false;
    }
    let mut current = node.parent();
    while let Some(ancestor) = current {
        let parent = ancestor.parent();
        if let Some(result) = ancestor_shadows(parsed, ancestor, parent, node, name, type_or_module) {
            return result;
        }
        current = parent;
    }
    false
}

fn let_binds_before(parsed: &ParsedFile, child: Node<'_>, before_byte: usize, name: &str) -> bool {
    child.kind() == "let_declaration"
        && child.end_byte() <= before_byte
        && child
            .child_by_field_name("pattern")
            .is_some_and(|pattern| pattern_binds(parsed, pattern, name))
}

fn block_resolves_to_let(
    parsed: &ParsedFile,
    block: Node<'_>,
    ident: Node<'_>,
    target_decl: Node<'_>,
    name: &str,
) -> Option<bool> {
    let mut cursor = block.walk();
    let mut last_let: Option<Node<'_>> = None;
    let mut has_item = false;
    for child in block.named_children(&mut cursor) {
        if let_binds_before(parsed, child, ident.start_byte(), name) {
            last_let = Some(child);
        } else if !has_item && item_matches(parsed, child, name, false) {
            has_item = true;
        }
    }
    if let Some(found) = last_let {
        return Some(found.id() == target_decl.id());
    }
    has_item.then_some(false)
}

fn block_step(
    parsed: &ParsedFile,
    block: Node<'_>,
    ident: Node<'_>,
    target_decl: Node<'_>,
    name: &str,
) -> Option<bool> {
    block_resolves_to_let(parsed, block, ident, target_decl, name)
        .or_else(|| node_within(block, target_decl).then_some(false))
}

pub fn resolves_to_let(parsed: &ParsedFile, ident: Node<'_>, target_decl: Node<'_>, name: &str) -> bool {
    let mut current = ident.parent();
    while let Some(ancestor) = current {
        if matches!(ancestor.kind(), "function_item" | "closure_expression") && !node_within(ancestor, target_decl) {
            return false;
        }
        if ancestor.kind() == "block"
            && let Some(matched) = block_step(parsed, ancestor, ident, target_decl, name)
        {
            return matched;
        }
        if value_ancestor_shadows(parsed, ancestor, ident, name) {
            return false;
        }
        current = ancestor.parent();
    }
    false
}
