use std::collections::HashMap;

use tree_sitter::Node;

use crate::checks::core::placement::cohesion::shared::Set;
use crate::checks::core::placement::common::is_plain_identifier;
use crate::syntax::python_calls::imported_names_in;
use crate::syntax::python_scopes::parameters;
use crate::syntax::{COMPREHENSION_KINDS, NESTED_SCOPE_KINDS, ParsedFile, named_children};

use super::references::{LOCAL_BINDING_KINDS, bound_names, field_children, identifiers, nested_references};

fn is_reference_scope(kind: &str) -> bool {
    NESTED_SCOPE_KINDS.contains(&kind) || COMPREHENSION_KINDS.contains(&kind)
}

fn scan_member<'tree>(
    member: Node<'tree>,
    parsed: &ParsedFile,
    local: &mut Set,
    raw_references: &mut Set,
    nested: &mut Vec<Node<'tree>>,
    pending: &mut Vec<Node<'tree>>,
) {
    let kind = member.kind();
    if kind == "identifier" {
        if is_plain_identifier(member) {
            raw_references.insert(parsed.node_text(member).to_string());
        }
        return;
    }
    if LOCAL_BINDING_KINDS.contains(&kind) {
        local.extend(bound_names(member, parsed));
    } else if matches!(kind, "import_statement" | "import_from_statement") {
        local.extend(imported_names_in(&parsed.text, member));
    }
    if is_reference_scope(kind) {
        nested.push(member);
        return;
    }
    let mut cursor = member.walk();
    pending.extend(member.named_children(&mut cursor));
}

fn scan_module_body<'tree>(
    root: Node<'tree>,
    parsed: &ParsedFile,
    local: &mut Set,
    raw_references: &mut Set,
    nested: &mut Vec<Node<'tree>>,
) {
    let mut pending = named_children(root);
    while let Some(member) = pending.pop() {
        scan_member(member, parsed, local, raw_references, nested, &mut pending);
    }
}

fn extend_fields(node: Node<'_>, fields: &[&str], parsed: &ParsedFile, found: &mut Set) {
    for field in fields {
        for child in field_children(node, field) {
            found.extend(identifiers(child, parsed));
        }
    }
}

fn signature_references(node: Node<'_>, params: &HashMap<String, Node<'_>>, parsed: &ParsedFile) -> Set {
    let mut found = Set::default();
    extend_fields(node, &["superclasses", "return_type"], parsed, &mut found);
    for parameter in params.values() {
        extend_fields(*parameter, &["value", "type"], parsed, &mut found);
    }
    found
}

fn scope_body(node: Node<'_>) -> Node<'_> {
    if COMPREHENSION_KINDS.contains(&node.kind()) {
        node
    } else {
        node.child_by_field_name("body").unwrap_or(node)
    }
}

fn inner_shadowed(node: Node<'_>, shadowed: &Set, masked: &Set) -> Set {
    if node.kind() == "class_definition" {
        shadowed.clone()
    } else {
        masked.clone()
    }
}

pub(super) fn module_references(node: Node<'_>, parsed: &ParsedFile, shadowed: &Set) -> Set {
    if !is_reference_scope(node.kind()) {
        return identifiers(node, parsed).difference(shadowed).cloned().collect();
    }
    let params = parameters(&parsed.text, node);
    let mut local: Set = params.keys().cloned().collect();
    let mut raw_references = Set::default();
    let mut nested = Vec::new();
    scan_module_body(scope_body(node), parsed, &mut local, &mut raw_references, &mut nested);
    let masked: Set = shadowed.union(&local).cloned().collect();
    let mut references: Set = raw_references.difference(&masked).cloned().collect();
    references.extend(nested_references(
        nested,
        parsed,
        &inner_shadowed(node, shadowed, &masked),
        module_references,
    ));
    references.extend(
        signature_references(node, &params, parsed)
            .difference(shadowed)
            .cloned(),
    );
    references
}
