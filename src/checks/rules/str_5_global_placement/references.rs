use tree_sitter::{Node, TreeCursor};

use crate::checks::core::placement::cohesion::shared::Set;
use crate::syntax::ParsedFile;
use crate::syntax::fields::{child_by_field_id, field_ids};
use crate::syntax::python_scopes::own_nodes;

pub(super) use super::attr_meta::{AttrMeta, collect_identifiers, collect_identifiers_into};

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
const SCRIPT_LOCAL_KINDS: &[&str] = &["variable_declarator"];
const SCRIPT_REF_KINDS: &[&str] = &["identifier", "shorthand_property_identifier"];
const SCRIPT_SCOPE_KINDS: &[&str] = &[
    "function_declaration",
    "generator_function_declaration",
    "function_expression",
    "generator_function",
    "arrow_function",
    "method_definition",
    "class_declaration",
    "class",
];

pub(super) fn identifiers(node: Node<'_>, parsed: &ParsedFile) -> Set {
    collect_identifiers(node, parsed, None)
}

fn is_name_field(field: Option<std::num::NonZeroU16>, meta: &AttrMeta) -> bool {
    field.is_some() && (field == meta.name_field || field == meta.left_field || field == meta.alias_field)
}

fn push_target_names(target: Node<'_>, parsed: &ParsedFile, meta: &AttrMeta, out: &mut Set) {
    if target.kind_id() == meta.ident_id {
        out.insert(parsed.node_text(target).to_string());
    } else {
        collect_identifiers_into(target, parsed, None, out);
    }
}

fn collect_name_targets<'tree>(binding: Node<'tree>, meta: &AttrMeta) -> Vec<Node<'tree>> {
    let mut cursor = binding.walk();
    if !cursor.goto_first_child() {
        return Vec::new();
    }
    let mut targets = Vec::new();
    loop {
        if is_name_field(cursor.field_id(), meta) {
            targets.push(cursor.node());
        }
        if !cursor.goto_next_sibling() {
            return targets;
        }
    }
}

pub(super) fn bound_names_into(binding: Node<'_>, parsed: &ParsedFile, out: &mut Set) {
    if binding.child_count() == 0 {
        return;
    }
    let meta = AttrMeta::for_language(parsed.language);
    let targets = collect_name_targets(binding, meta);
    if targets
        .iter()
        .any(|target| meta.is_mutation_target_kind(target.kind_id()))
    {
        return;
    }
    for target in targets {
        push_target_names(target, parsed, meta, out);
    }
}

pub(super) fn collect_definition_names(item: Node<'_>, parsed: &ParsedFile) -> Set {
    let mut names = Set::default();
    bound_names_into(item, parsed, &mut names);
    let mut cursor = item.walk();
    if !cursor.goto_first_child() {
        return names;
    }
    loop {
        if cursor.node().is_named() {
            bound_names_into(cursor.node(), parsed, &mut names);
        }
        if !cursor.goto_next_sibling() {
            return names;
        }
    }
}

pub(super) fn bound_names(binding: Node<'_>, parsed: &ParsedFile) -> Set {
    let mut out = Set::default();
    bound_names_into(binding, parsed, &mut out);
    out
}

fn is_script_scope(kind: &str) -> bool {
    SCRIPT_SCOPE_KINDS.contains(&kind)
}

fn collect_parameter_names(
    cursor: &mut TreeCursor<'_>,
    parsed: &ParsedFile,
    pattern: Option<std::num::NonZeroU16>,
    out: &mut Set,
) {
    if !cursor.goto_first_child() {
        return;
    }
    loop {
        let param = cursor.node();
        if param.is_named() {
            let target = child_by_field_id(param, pattern).unwrap_or(param);
            collect_identifiers_into(target, parsed, None, out);
        }
        if !cursor.goto_next_sibling() {
            break;
        }
    }
}

fn script_parameters(node: Node<'_>, parsed: &ParsedFile) -> Set {
    let fields = field_ids(parsed.language);
    let mut out = Set::default();
    if let Some(parameters) = child_by_field_id(node, fields.parameters) {
        let mut cursor = parameters.walk();
        collect_parameter_names(&mut cursor, parsed, fields.pattern, &mut out);
        return out;
    }
    if let Some(parameter) = child_by_field_id(node, fields.parameter) {
        collect_identifiers_into(parameter, parsed, None, &mut out);
    }
    out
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
        let name = child_by_field_id(member, field_ids(parsed.language).name)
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

pub(super) fn script_references(node: Node<'_>, parsed: &ParsedFile, shadowed: &Set) -> Set {
    let fields = field_ids(parsed.language);
    let Some(body) = child_by_field_id(node, fields.body) else {
        return identifiers(node, parsed).difference(shadowed).cloned().collect();
    };
    if !is_script_scope(node.kind()) {
        return identifiers(node, parsed).difference(shadowed).cloned().collect();
    }
    let mut local = script_parameters(node, parsed);
    let mut raw_references = Set::default();
    let mut nested = Vec::new();
    for member in own_nodes(body, SCRIPT_SCOPE_KINDS, None) {
        scan_script_member(member, parsed, &mut local, &mut raw_references, &mut nested);
    }
    let masked: Set = shadowed.union(&local).cloned().collect();
    let mut found: Set = raw_references.difference(&masked).cloned().collect();
    found.extend(super::python::nested_references(
        nested,
        parsed,
        &inner_shadowed(node, shadowed, &masked),
        script_references,
    ));
    found
}
