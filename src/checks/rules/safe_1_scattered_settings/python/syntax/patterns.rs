use super::super::super::branches::PY_FN_KINDS;
use super::super::types::{COMPREHENSION_KINDS, EnvScopes, PATTERN_CONTAINERS, PATTERN_PARENT_KINDS};
use crate::checks::rules::safe_1_scattered_settings::shared::ancestors;
use crate::syntax::fields::{child_by_field_id, field_ids};
use crate::syntax::{ParsedFile, named_children};
use rustc_hash::FxHashSet;
use tree_sitter::Node;

fn push_pattern_children<'t>(parsed: &ParsedFile, node: Node<'t>, out: &mut Vec<Node<'t>>) {
    let kind = parsed.kind_of(node);
    let fields = field_ids(parsed.language);
    match kind {
        "as_pattern" => out.extend(child_by_field_id(node, fields.alias)),
        "as_pattern_target" | "list_splat_pattern" | "splat_pattern" => out.extend(node.named_child(0)),
        "keyword_pattern" if node.named_child_count() >= 2 => out.extend(node.named_child(1)),
        "dict_pattern" => push_matching_children(node, out, |child| parsed.kind_of(child) != "string"),
        "class_pattern" => push_matching_children(node, out, |child| {
            matches!(parsed.kind_of(child), "case_pattern" | "splat_pattern")
        }),
        kind if PATTERN_CONTAINERS.contains(&kind) => push_matching_children(node, out, |_| true),
        _ => {}
    }
}

fn push_matching_children<'t>(node: Node<'t>, out: &mut Vec<Node<'t>>, pred: impl Fn(Node<'t>) -> bool) {
    let mut cursor = node.walk();
    if !cursor.goto_first_child() {
        return;
    }
    loop {
        let child = cursor.node();
        if child.is_named() && pred(child) {
            out.push(child);
        }
        if !cursor.goto_next_sibling() {
            break;
        }
    }
}

fn record_identifier(parsed: &ParsedFile, node: Node<'_>, out: &mut FxHashSet<String>) {
    let name = parsed.node_text(node);
    if !name.is_empty() && name != "_" {
        out.insert(name.to_string());
    }
}

fn single_dotted_child<'t>(parsed: &ParsedFile, node: Node<'t>, kind: &str) -> Option<Node<'t>> {
    if kind != "dotted_name" || node.named_child_count() != 1 {
        return None;
    }
    let parent = node.parent()?;
    PATTERN_PARENT_KINDS
        .contains(&parsed.kind_of(parent))
        .then(|| node.named_child(0))
        .flatten()
}

fn collect_bound_identifiers(parsed: &ParsedFile, root: Option<Node<'_>>, out: &mut FxHashSet<String>) {
    let Some(root) = root else {
        return;
    };
    let mut pending = vec![root];
    while let Some(node) = pending.pop() {
        let kind = parsed.kind_of(node);
        if kind == "identifier" {
            record_identifier(parsed, node, out);
        } else if let Some(child) = single_dotted_child(parsed, node, kind) {
            pending.push(child);
        } else {
            push_pattern_children(parsed, node, &mut pending);
        }
    }
}

pub(crate) fn bound_identifiers(parsed: &ParsedFile, node: Option<Node<'_>>) -> FxHashSet<String> {
    let mut out = FxHashSet::default();
    collect_bound_identifiers(parsed, node, &mut out);
    out
}

pub(crate) fn with_bound_names(parsed: &ParsedFile, ancestor: Node<'_>) -> FxHashSet<String> {
    let clause = named_children(ancestor)
        .into_iter()
        .find(|child| parsed.kind_of(*child) == "with_clause");
    let items = clause.map(named_children).unwrap_or_default();
    let fields = field_ids(parsed.language);
    let mut out = FxHashSet::default();
    for item in items {
        let Some(value) = child_by_field_id(item, fields.value) else {
            continue;
        };
        if parsed.kind_of(value) == "as_pattern" {
            collect_bound_identifiers(parsed, child_by_field_id(value, fields.alias), &mut out);
        }
    }
    out
}

fn collect_block_names(parsed: &ParsedFile, ancestor: Node<'_>, kind: &str, out: &mut FxHashSet<String>) {
    if matches!(kind, "except_clause" | "except_group_clause" | "case_clause") {
        let target_kind = if kind == "case_clause" {
            "case_pattern"
        } else {
            "as_pattern"
        };
        let mut matched = Vec::new();
        push_matching_children(ancestor, &mut matched, |child| parsed.kind_of(child) == target_kind);
        for child in matched {
            collect_bound_identifiers(parsed, Some(child), out);
        }
        return;
    }
    if COMPREHENSION_KINDS.contains(&kind) {
        let left_field = field_ids(parsed.language).left;
        let mut matched = Vec::new();
        push_matching_children(ancestor, &mut matched, |child| parsed.kind_of(child) == "for_in_clause");
        for child in matched {
            collect_bound_identifiers(parsed, child_by_field_id(child, left_field), out);
        }
    }
}

pub(crate) fn block_shadowed_names(parsed: &ParsedFile, node: Node<'_>, stop_at_function: bool) -> FxHashSet<String> {
    let mut out = FxHashSet::default();
    let mut current = node.parent();
    while let Some(ancestor) = current {
        let kind = parsed.kind_of(ancestor);
        if stop_at_function && PY_FN_KINDS.contains(&kind) {
            break;
        }
        collect_block_names(parsed, ancestor, kind, &mut out);
        current = ancestor.parent();
    }
    out
}

pub(crate) fn is_locally_shadowed(parsed: &ParsedFile, node: Node<'_>, name: &str, scopes: &EnvScopes<'_>) -> bool {
    block_shadowed_names(parsed, node, false).contains(name)
        || ancestors(node).any(|scope| {
            PY_FN_KINDS.contains(&parsed.kind_of(scope))
                && scopes
                    .get(&scope.id())
                    .is_some_and(|(_, declared)| declared.contains(name))
        })
}
