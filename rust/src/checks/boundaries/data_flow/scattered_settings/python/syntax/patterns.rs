use super::super::super::branches::PY_FN_KINDS;
use super::super::types::{COMPREHENSION_KINDS, EnvScopes, PATTERN_CONTAINERS, PATTERN_PARENT_KINDS};
use crate::checks::boundaries::data_flow::scattered_settings::shared::ancestors;
use crate::syntax::{ParsedFile, named_children};
use rustc_hash::FxHashSet;
use tree_sitter::Node;

fn pattern_children(node: Node<'_>) -> Vec<Node<'_>> {
    match node.kind() {
        "as_pattern" => node.child_by_field_name("alias").into_iter().collect(),
        "as_pattern_target" | "list_splat_pattern" | "splat_pattern" => node.named_child(0).into_iter().collect(),
        "dict_pattern" => named_children(node)
            .into_iter()
            .filter(|child| child.kind() != "string")
            .collect(),
        "keyword_pattern" => (node.named_child_count() >= 2)
            .then(|| node.named_child(1))
            .flatten()
            .into_iter()
            .collect(),
        "class_pattern" => named_children(node)
            .into_iter()
            .filter(|child| matches!(child.kind(), "case_pattern" | "splat_pattern"))
            .collect(),
        kind if PATTERN_CONTAINERS.contains(&kind) => named_children(node),
        _ => Vec::new(),
    }
}

pub(crate) fn bound_identifiers(parsed: &ParsedFile, node: Option<Node<'_>>) -> FxHashSet<String> {
    let Some(node) = node else {
        return FxHashSet::default();
    };
    if node.kind() == "identifier" {
        let name = parsed.node_text(node);
        return (!name.is_empty() && name != "_")
            .then(|| name.to_string())
            .into_iter()
            .collect();
    }
    if node.kind() == "dotted_name"
        && node.named_child_count() == 1
        && let Some(parent) = node.parent()
        && PATTERN_PARENT_KINDS.contains(&parent.kind())
    {
        return bound_identifiers(parsed, node.named_child(0));
    }
    pattern_children(node)
        .into_iter()
        .flat_map(|child| bound_identifiers(parsed, Some(child)))
        .collect()
}

pub(crate) fn with_bound_names(parsed: &ParsedFile, ancestor: Node<'_>) -> FxHashSet<String> {
    let clause = named_children(ancestor)
        .into_iter()
        .find(|child| child.kind() == "with_clause");
    let items = clause.map(named_children).unwrap_or_default();
    items
        .into_iter()
        .filter_map(|item| item.child_by_field_name("value"))
        .filter(|value| value.kind() == "as_pattern")
        .flat_map(|value| bound_identifiers(parsed, value.child_by_field_name("alias")))
        .collect()
}

fn block_names(parsed: &ParsedFile, ancestor: Node<'_>) -> FxHashSet<String> {
    if matches!(ancestor.kind(), "except_clause" | "except_group_clause" | "case_clause") {
        let target_kind = if ancestor.kind() == "case_clause" {
            "case_pattern"
        } else {
            "as_pattern"
        };
        return named_children(ancestor)
            .into_iter()
            .filter(|child| child.kind() == target_kind)
            .flat_map(|child| bound_identifiers(parsed, Some(child)))
            .collect();
    }
    if COMPREHENSION_KINDS.contains(&ancestor.kind()) {
        return named_children(ancestor)
            .into_iter()
            .filter(|child| child.kind() == "for_in_clause")
            .flat_map(|child| bound_identifiers(parsed, child.child_by_field_name("left")))
            .collect();
    }
    FxHashSet::default()
}

pub(crate) fn block_shadowed_names(parsed: &ParsedFile, node: Node<'_>, stop_at_function: bool) -> FxHashSet<String> {
    ancestors(node)
        .take_while(|ancestor| !stop_at_function || !PY_FN_KINDS.contains(&ancestor.kind()))
        .flat_map(|ancestor| block_names(parsed, ancestor))
        .collect()
}

pub(crate) fn is_locally_shadowed(parsed: &ParsedFile, node: Node<'_>, name: &str, scopes: &EnvScopes<'_>) -> bool {
    block_shadowed_names(parsed, node, false).contains(name)
        || ancestors(node).any(|scope| {
            PY_FN_KINDS.contains(&scope.kind())
                && scopes
                    .get(&scope.id())
                    .is_some_and(|(_, declared)| declared.contains(name))
        })
}
