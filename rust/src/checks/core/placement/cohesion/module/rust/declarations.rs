use rustc_hash::FxHashSet;
use tree_sitter::Node;

use crate::checks::core::placement::common::is_cfg_test_attribute;
use crate::syntax::parsing::compact_str;
use crate::syntax::{named_children, named_subtree, node_text};

pub(super) const NAMED_KINDS: &[&str] = &[
    "function_item",
    "struct_item",
    "enum_item",
    "trait_item",
    "const_item",
    "static_item",
    "type_item",
];
const VALUE_KINDS: &[&str] = &["const_item", "static_item", "type_item"];
const IGNORED_KINDS: &[&str] = &[
    "attribute_item",
    "inner_attribute_item",
    "line_comment",
    "block_comment",
];
const ATTRIBUTE_KINDS: &[&str] = &["attribute_item", "inner_attribute_item"];

pub(super) struct Declarations<'tree, 'text> {
    pub(super) items: Vec<(Node<'tree>, Option<&'text str>)>,
    pub(super) public: FxHashSet<&'text str>,
}

fn previous_attributes<'a>(node: Node<'a>) -> impl Iterator<Item = Node<'a>> {
    std::iter::successors(node.prev_named_sibling(), |previous| previous.prev_named_sibling())
        .take_while(|previous| ATTRIBUTE_KINDS.contains(&previous.kind()) || IGNORED_KINDS.contains(&previous.kind()))
        .filter(|previous| ATTRIBUTE_KINDS.contains(&previous.kind()))
}

fn test_attribute(text: &str, node: Node<'_>) -> bool {
    let raw = node_text(text, node);
    if is_cfg_test_attribute(raw) {
        return true;
    }
    let compact = compact_str(raw);
    let name = compact.trim_start_matches("#[").trim_end_matches(']');
    name == "test" || name.ends_with("::test") || name.starts_with("test_case")
}

fn test_item(text: &str, node: Node<'_>) -> bool {
    previous_attributes(node).any(|attribute| test_attribute(text, attribute))
}

pub(super) fn active_items<'tree>(text: &str, root: Node<'tree>) -> Option<Vec<Node<'tree>>> {
    let children = named_children(root);
    if children
        .iter()
        .any(|node| node.kind() == "inner_attribute_item" && is_cfg_test_attribute(node_text(text, *node)))
    {
        return None;
    }
    Some(
        children
            .into_iter()
            .filter(|node| !IGNORED_KINDS.contains(&node.kind()) && !test_item(text, *node))
            .collect(),
    )
}

fn bodyless_mod(node: &Node<'_>) -> bool {
    node.kind() == "mod_item" && node.child_by_field_name("body").is_none()
}

fn barrel_item(node: &Node<'_>) -> bool {
    node.kind() == "use_declaration" || bodyless_mod(node)
}

pub(super) fn pure_barrel(items: &[Node<'_>]) -> bool {
    items.iter().any(|node| node.kind() == "use_declaration") && items.iter().all(barrel_item)
}

pub(super) fn exempt_content(items: &[Node<'_>]) -> bool {
    let values = items.iter().any(|node| VALUE_KINDS.contains(&node.kind()));
    let only_values = values
        && items
            .iter()
            .all(|node| VALUE_KINDS.contains(&node.kind()) || barrel_item(node));
    only_values || pure_barrel(items)
}

pub(super) fn supported_context(items: &[Node<'_>]) -> bool {
    items
        .iter()
        .all(|node| NAMED_KINDS.contains(&node.kind()) || node.kind() == "impl_item" || barrel_item(node))
}

fn item_name<'a>(text: &'a str, node: Node<'_>) -> Option<&'a str> {
    if !NAMED_KINDS.contains(&node.kind()) {
        return None;
    }
    let name = node_text(text, node.child_by_field_name("name")?).trim_start_matches("r#");
    (!name.is_empty()).then_some(name)
}

fn public_item(text: &str, node: Node<'_>) -> bool {
    named_children(node)
        .into_iter()
        .find(|child| child.kind() == "visibility_modifier")
        .is_some_and(|visibility| {
            matches!(
                compact_str(node_text(text, visibility)).as_ref(),
                "pub" | "pub(crate)" | "pub(super)"
            )
        })
}

fn declaration_item<'tree, 'text>(text: &'text str, node: Node<'tree>) -> Option<(Node<'tree>, Option<&'text str>)> {
    if node.kind() == "impl_item" {
        return Some((node, None));
    }
    item_name(text, node).map(|name| (node, Some(name)))
}

pub(super) fn declarations<'tree, 'text>(text: &'text str, items: &[Node<'tree>]) -> Declarations<'tree, 'text> {
    let public = items
        .iter()
        .filter(|node| public_item(text, **node))
        .filter_map(|node| item_name(text, *node))
        .collect();
    let items = items.iter().filter_map(|node| declaration_item(text, *node)).collect();
    Declarations { items, public }
}

fn reference_name<'a>(text: &'a str, node: Node<'_>, declared: &FxHashSet<&'a str>) -> Option<&'a str> {
    if !matches!(node.kind(), "identifier" | "type_identifier") {
        return None;
    }
    let name = node_text(text, node).trim_start_matches("r#");
    declared.contains(name).then_some(name)
}

pub(super) fn references<'a>(text: &'a str, node: Node<'_>, declared: &FxHashSet<&'a str>) -> Vec<&'a str> {
    let mut seen = FxHashSet::default();
    let mut nodes = vec![node];
    nodes.extend(previous_attributes(node));
    nodes
        .into_iter()
        .flat_map(named_subtree)
        .filter_map(|candidate| reference_name(text, candidate, declared))
        .filter(|name| seen.insert(*name))
        .collect()
}
