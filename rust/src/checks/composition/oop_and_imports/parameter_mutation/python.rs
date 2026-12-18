use rustc_hash::FxHashSet;
use tree_sitter::Node;

use super::{Facts, Params};
use crate::syntax::python_scopes::{named_parameters, own_nodes};
use crate::syntax::{NESTED_SCOPE_KINDS, ParsedFile, named_children};

const IN_PLACE_TEXT: &str = "append extend insert pop remove clear update setdefault add discard sort reverse";
const MUTABLE_TEXT: &str = "list dict set bytearray defaultdict OrderedDict deque List Dict Set DefaultDict Deque MutableMapping MutableSequence MutableSet";
const SCAN_TEXT: &str = "assignment augmented_assignment delete_statement call";
const BINDING_TEXT: &str = "global_statement nonlocal_statement assignment augmented_assignment for_statement for_in_clause named_expression as_pattern";
const PATTERN_TEXT: &str =
    "pattern_list tuple_pattern list_pattern list_splat_pattern as_pattern_target tuple list parenthesized_expression";

pub(super) const FACTS: Facts = Facts {
    python: true,
    candidate,
    functions,
    parameters,
    mutation,
    rebound,
    shadowed: None,
    scopes: NESTED_SCOPE_KINDS,
    scan_kinds: SCAN_TEXT,
};

fn candidate(parsed: &ParsedFile) -> bool {
    parsed.text.contains("def ")
        && (parsed.text.contains('[')
            || IN_PLACE_TEXT
                .split_whitespace()
                .any(|token| parsed.text.contains(token)))
}

fn functions(parsed: &ParsedFile) -> Vec<(Node<'_>, &str)> {
    named_children(parsed.root())
        .into_iter()
        .filter(|node| node.kind() == "function_definition")
        .filter_map(|node| {
            let name = parsed.text_of(node.child_by_field_name("name")).unwrap_or("");
            (!name.starts_with("test_") && !name.starts_with('_')).then_some((node, name))
        })
        .collect()
}

fn mutable_annotation(parsed: &ParsedFile, group: &Node<'_>) -> bool {
    group
        .child_by_field_name("type")
        .and_then(|annotation| type_name(parsed, annotation))
        .is_some_and(|name| MUTABLE_TEXT.split_whitespace().any(|known| known == name))
}

fn parameters(parsed: &ParsedFile, function: Node<'_>, _shadowed: &FxHashSet<String>) -> Params {
    let declared: Vec<(String, Node<'_>)> = named_parameters(&parsed.text, function)
        .into_iter()
        .filter(|(name, _)| !matches!(name.as_str(), "self" | "cls"))
        .collect();
    let collections = declared
        .iter()
        .filter(|(_, group)| mutable_annotation(parsed, group))
        .map(|(name, _)| name.clone())
        .collect();
    Params {
        declared: declared.into_iter().map(|(name, _)| name).collect(),
        collections,
        typed: Default::default(),
    }
}

fn mutation<'a>(parsed: &'a ParsedFile, node: Node<'_>, params: &Params) -> Option<&'a str> {
    if node.kind() != "call" {
        let name = write_targets(node)
            .into_iter()
            .find_map(|target| subscript_root(parsed, target))?;
        return params.declared.contains(name).then_some(name);
    }
    let callee = node
        .child_by_field_name("function")
        .filter(|node| node.kind() == "attribute")?;
    let receiver = callee
        .child_by_field_name("object")
        .filter(|node| node.kind() == "identifier")?;
    let attribute = parsed.text_of(callee.child_by_field_name("attribute"))?;
    let name = parsed.node_text(receiver);
    let in_place = IN_PLACE_TEXT.split_whitespace().any(|known| known == attribute);
    (in_place && params.collections.contains(name)).then_some(name)
}

fn rebound<'a>(parsed: &'a ParsedFile, definition: Node<'a>) -> FxHashSet<String> {
    let kinds: Vec<&str> = BINDING_TEXT.split_whitespace().collect();
    own_nodes(definition, NESTED_SCOPE_KINDS, Some(&kinds))
        .into_iter()
        .flat_map(|node| bound_names(parsed, node))
        .map(str::to_string)
        .collect()
}

pub(super) fn callback_names(parsed: &ParsedFile) -> FxHashSet<&str> {
    parsed
        .nodes_of(&["identifier"])
        .into_iter()
        .filter(|name| {
            name.parent().is_some_and(|holder| {
                holder.kind() != "function_definition"
                    && !(holder.kind() == "call" && holder.child_by_field_name("function") == Some(*name))
            })
        })
        .map(|name| parsed.node_text(name))
        .collect()
}

fn write_targets(node: Node<'_>) -> Vec<Node<'_>> {
    let target = match node.kind() {
        "assignment" | "augmented_assignment" => node.child_by_field_name("left"),
        "delete_statement" => named_children(node).first().copied(),
        _ => None,
    };
    target.map_or_else(Vec::new, |target| {
        std::iter::once(target).chain(named_children(target)).collect()
    })
}

fn subscript_root<'a>(parsed: &'a ParsedFile, target: Node<'_>) -> Option<&'a str> {
    let mut holder = target;
    while holder.kind() == "subscript" && parsed.child_nodes_by_field(holder, "subscript").len() == 1 {
        holder = holder.child_by_field_name("value").unwrap_or(holder);
        if holder.kind() == "identifier" {
            return Some(parsed.node_text(holder));
        }
    }
    None
}

fn binding_field(kind: &str) -> &'static str {
    match kind {
        "assignment" | "augmented_assignment" | "for_statement" | "for_in_clause" => "left",
        "named_expression" => "name",
        "as_pattern" => "alias",
        _ => "",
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
    } else if PATTERN_TEXT.split_whitespace().any(|known| known == current.kind()) {
        pending.extend(named_children(current));
    }
}

fn bound_names<'a>(parsed: &'a ParsedFile, node: Node<'a>) -> FxHashSet<&'a str> {
    let mut names = FxHashSet::default();
    if matches!(node.kind(), "global_statement" | "nonlocal_statement") {
        names.extend(named_children(node).into_iter().map(|name| parsed.node_text(name)));
    }
    let mut pending: Vec<Node<'a>> = node
        .child_by_field_name(binding_field(node.kind()))
        .into_iter()
        .collect();
    while let Some(current) = pending.pop() {
        expand_binding(parsed, current, &mut names, &mut pending);
    }
    names
}

fn type_name<'a>(parsed: &'a ParsedFile, annotation: Node<'_>) -> Option<&'a str> {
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
