use tree_sitter::Node;

use crate::checks::core::placement::cohesion::shared::Set;
use crate::checks::core::placement::common::is_plain_identifier;
use crate::syntax::python_scopes::own_nodes;
use crate::syntax::{FUNCTION_KINDS, ParsedFile, named_children};

pub(super) const NAME_FIELDS: &[&str] = &["name", "left", "alias"];
pub(super) const LOCAL_BINDING_KINDS: &[&str] = &[
    "assignment",
    "augmented_assignment",
    "named_expression",
    "for_statement",
    "for_in_clause",
    "function_definition",
    "class_definition",
    "as_pattern",
];
pub(super) const MUTATION_TARGET_KINDS: &[&str] =
    &["attribute", "subscript", "member_expression", "subscript_expression"];
const SCRIPT_LOCAL_KINDS: &[&str] = &["variable_declarator"];
const SCRIPT_REF_KINDS: &[&str] = &["identifier", "shorthand_property_identifier"];

pub(super) fn field_children<'tree>(node: Node<'tree>, field: &str) -> Vec<Node<'tree>> {
    let mut cursor = node.walk();
    node.children_by_field_name(field, &mut cursor).collect()
}

fn insert_indexed(child: Node<'_>, parsed: &ParsedFile, names: Option<&Set>, found: &mut Set) {
    if !child.kind().contains("identifier") || !is_plain_identifier(child) {
        return;
    }
    let name = parsed.node_text(child);
    if names.is_none_or(|names| names.contains(name)) {
        found.insert(name.to_string());
    }
}

pub(super) fn collect_identifiers(node: Node<'_>, parsed: &ParsedFile, names: Option<&Set>) -> Set {
    let mut found = Set::default();
    let mut pending = vec![node];
    while let Some(child) = pending.pop() {
        insert_indexed(child, parsed, names, &mut found);
        let mut cursor = child.walk();
        pending.extend(child.named_children(&mut cursor));
    }
    found
}

pub(super) fn identifiers(node: Node<'_>, parsed: &ParsedFile) -> Set {
    collect_identifiers(node, parsed, None)
}

fn single_target(target: Node<'_>, parsed: &ParsedFile) -> Set {
    if target.kind() == "identifier" {
        return [parsed.node_text(target).to_string()].into_iter().collect();
    }
    if MUTATION_TARGET_KINDS.contains(&target.kind()) {
        Set::default()
    } else {
        identifiers(target, parsed)
    }
}

pub(super) fn bound_names(binding: Node<'_>, parsed: &ParsedFile) -> Set {
    if binding.child_count() == 0 {
        return Set::default();
    }
    let mut targets = Vec::new();
    let mut cursor = binding.walk();
    for field in NAME_FIELDS {
        targets.extend(binding.children_by_field_name(field, &mut cursor));
    }
    if targets.len() == 1 {
        return single_target(targets[0], parsed);
    }
    if targets
        .iter()
        .any(|target| MUTATION_TARGET_KINDS.contains(&target.kind()))
    {
        return Set::default();
    }
    targets
        .into_iter()
        .flat_map(|target| identifiers(target, parsed))
        .collect()
}

fn is_script_scope(kind: &str) -> bool {
    FUNCTION_KINDS.contains(&kind) || matches!(kind, "class_declaration" | "class")
}

fn script_parameters(node: Node<'_>, parsed: &ParsedFile) -> Set {
    if let Some(parameters) = node.child_by_field_name("parameters") {
        return named_children(parameters)
            .into_iter()
            .flat_map(|parameter| identifiers(parameter.child_by_field_name("pattern").unwrap_or(parameter), parsed))
            .collect();
    }
    node.child_by_field_name("parameter")
        .map(|parameter| identifiers(parameter, parsed))
        .unwrap_or_default()
}

fn scan_script_member<'tree>(
    member: Node<'tree>,
    parsed: &ParsedFile,
    local: &mut Set,
    raw_references: &mut Set,
    nested: &mut Vec<Node<'tree>>,
) {
    let kind = member.kind();
    if SCRIPT_REF_KINDS.contains(&kind) {
        raw_references.insert(parsed.node_text(member).to_string());
        return;
    }
    if is_script_scope(kind) || SCRIPT_LOCAL_KINDS.contains(&kind) {
        let name = member
            .child_by_field_name("name")
            .map(|name| parsed.node_text(name))
            .unwrap_or("");
        local.insert(name.to_string());
    }
    if is_script_scope(kind) {
        nested.push(member);
    }
}

pub(super) fn inner_shadowed(node: Node<'_>, shadowed: &Set, masked: &Set) -> Set {
    if matches!(node.kind(), "class" | "class_declaration") {
        shadowed.clone()
    } else {
        masked.clone()
    }
}

pub(super) fn nested_references(
    nested: Vec<Node<'_>>,
    parsed: &ParsedFile,
    shadowed: &Set,
    recurse: fn(Node<'_>, &ParsedFile, &Set) -> Set,
) -> Set {
    nested
        .into_iter()
        .flat_map(|member| recurse(member, parsed, shadowed))
        .collect()
}

pub(super) fn script_references(node: Node<'_>, parsed: &ParsedFile, shadowed: &Set) -> Set {
    let Some(body) = node.child_by_field_name("body") else {
        return identifiers(node, parsed).difference(shadowed).cloned().collect();
    };
    if !is_script_scope(node.kind()) {
        return identifiers(node, parsed).difference(shadowed).cloned().collect();
    }
    let mut local = script_parameters(node, parsed);
    let mut raw_references = Set::default();
    let mut nested = Vec::new();
    let mut scopes = FUNCTION_KINDS.to_vec();
    scopes.extend(["class_declaration", "class"]);
    for member in own_nodes(body, &scopes, None) {
        scan_script_member(member, parsed, &mut local, &mut raw_references, &mut nested);
    }
    let masked: Set = shadowed.union(&local).cloned().collect();
    let mut found: Set = raw_references.difference(&masked).cloned().collect();
    found.extend(nested_references(
        nested,
        parsed,
        &inner_shadowed(node, shadowed, &masked),
        script_references,
    ));
    found
}
