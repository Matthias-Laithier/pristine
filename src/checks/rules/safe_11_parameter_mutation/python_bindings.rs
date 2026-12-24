use rustc_hash::FxHashSet;
use tree_sitter::Node;

use crate::syntax::{ParsedFile, named_children};

pub(super) const MUTABLE_TYPES: &[&str] = &[
    "list",
    "dict",
    "set",
    "bytearray",
    "defaultdict",
    "OrderedDict",
    "deque",
    "List",
    "Dict",
    "Set",
    "DefaultDict",
    "Deque",
    "MutableMapping",
    "MutableSequence",
    "MutableSet",
];
pub(super) const PATTERN_KINDS: &[&str] = &[
    "pattern_list",
    "tuple_pattern",
    "list_pattern",
    "list_splat_pattern",
    "as_pattern_target",
    "tuple",
    "list",
    "parenthesized_expression",
];

fn binding_field(kind: &str) -> Option<&'static str> {
    match kind {
        "assignment" | "augmented_assignment" | "for_statement" | "for_in_clause" => Some("left"),
        "named_expression" => Some("name"),
        "as_pattern" => Some("alias"),
        _ => None,
    }
}

fn expand_binding<'a>(
    parsed: &'a ParsedFile,
    current: Node<'a>,
    names: &mut FxHashSet<&'a str>,
    pending: &mut Vec<Node<'a>>,
) {
    if current.kind() == "identifier" {
        names.insert(parsed.node_text(current));
    } else if PATTERN_KINDS.contains(&current.kind()) {
        pending.extend(named_children(current));
    }
}

pub(super) fn bound_names<'a>(parsed: &'a ParsedFile, node: Node<'a>) -> FxHashSet<&'a str> {
    let mut names = FxHashSet::default();
    if matches!(node.kind(), "global_statement" | "nonlocal_statement") {
        names.extend(named_children(node).into_iter().map(|name| parsed.node_text(name)));
    }
    let mut pending: Vec<Node<'a>> = binding_field(node.kind())
        .and_then(|field| node.child_by_field_name(field))
        .into_iter()
        .collect();
    while let Some(current) = pending.pop() {
        expand_binding(parsed, current, &mut names, &mut pending);
    }
    names
}

pub(super) fn type_name<'a>(parsed: &'a ParsedFile, annotation: Node<'_>) -> Option<&'a str> {
    let kind = annotation.kind();
    if kind == "type" && annotation.named_child_count() > 0 {
        return type_name(parsed, annotation.named_child(0)?);
    }
    if matches!(kind, "generic_type" | "subscript") && annotation.named_child_count() > 0 {
        let outer = type_name(parsed, annotation.named_child(0)?)?;
        return if outer == "Optional" {
            type_name(parsed, named_children(annotation).last().copied()?)
        } else {
            Some(outer)
        };
    }
    if kind == "union_type" {
        let mut names: FxHashSet<Option<&str>> = named_children(annotation)
            .into_iter()
            .map(|member| type_name(parsed, member))
            .collect();
        names.remove(&Some("None"));
        return (names.len() == 1).then(|| names.into_iter().next().flatten()).flatten();
    }
    matches!(kind, "identifier" | "attribute" | "none").then(|| {
        let raw = parsed.node_text(annotation);
        raw.rsplit_once('.').map_or(raw, |(_, name)| name)
    })
}
