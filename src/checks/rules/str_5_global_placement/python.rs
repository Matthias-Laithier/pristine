use std::collections::HashMap;
use std::num::NonZeroU16;

use tree_sitter::Node;

use crate::checks::core::placement::cohesion::shared::Set;
use crate::syntax::fields::{child_by_field_id, field_ids};
use crate::syntax::python_calls::imported_names_in;
use crate::syntax::python_scopes::parameters;
use crate::syntax::{COMPREHENSION_KINDS, Language, NESTED_SCOPE_KINDS, ParsedFile};

use super::attr_meta::{AttrMeta, collect_identifiers_into, first_named_child, next_named_sibling_or_parent};
use super::references::{LOCAL_BINDING_KINDS, bound_names_into, identifiers};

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

fn is_reference_scope(kind: &str) -> bool {
    NESTED_SCOPE_KINDS.contains(&kind) || COMPREHENSION_KINDS.contains(&kind)
}

struct ModuleScan<'tree> {
    local: Set,
    raw_references: Set,
    nested: Vec<Node<'tree>>,
}

fn record_member<'tree>(
    member: Node<'tree>,
    is_attr_target: bool,
    parsed: &ParsedFile,
    meta: &AttrMeta,
    scan: &mut ModuleScan<'tree>,
) -> bool {
    if member.kind_id() == meta.ident_id {
        if !is_attr_target {
            scan.raw_references.insert(parsed.node_text(member).to_string());
        }
        return false;
    }
    let kind = member.kind();
    if LOCAL_BINDING_KINDS.contains(&kind) {
        bound_names_into(member, parsed, &mut scan.local);
    } else if matches!(kind, "import_statement" | "import_from_statement") {
        scan.local.extend(imported_names_in(&parsed.text, member));
    }
    if is_reference_scope(kind) {
        scan.nested.push(member);
        return false;
    }
    !meta.is_leaf(member.kind_id())
}

fn scan_module_body<'tree>(root: Node<'tree>, parsed: &ParsedFile, local: Set) -> ModuleScan<'tree> {
    let meta = AttrMeta::for_language(parsed.language);
    let mut scan = ModuleScan {
        local,
        raw_references: Set::default(),
        nested: Vec::new(),
    };
    let mut cursor = root.walk();
    if !first_named_child(&mut cursor) {
        return scan;
    }
    let mut depth = 1usize;
    let mut is_attr_target = meta.is_attr_node(root.kind_id()) && cursor.field_id() == meta.field_id;
    loop {
        let member = cursor.node();
        let parent_is_attr = meta.is_attr_node(member.kind_id());
        if record_member(member, is_attr_target, parsed, meta, &mut scan) && first_named_child(&mut cursor) {
            depth += 1;
            is_attr_target = parent_is_attr && cursor.field_id() == meta.field_id;
            continue;
        }
        if !next_named_sibling_or_parent(&mut cursor, &mut depth) {
            return scan;
        }
        is_attr_target = cursor.node().parent().is_some_and(|p| meta.is_attr_node(p.kind_id()))
            && cursor.field_id() == meta.field_id;
    }
}

fn extend_field_id(node: Node<'_>, field_id: Option<NonZeroU16>, parsed: &ParsedFile, found: &mut Set) {
    let Some(id) = field_id else {
        return;
    };
    let mut cursor = node.walk();
    if !cursor.goto_first_child() {
        return;
    }
    loop {
        if cursor.field_id() == Some(id) {
            collect_identifiers_into(cursor.node(), parsed, None, found);
        }
        if !cursor.goto_next_sibling() {
            break;
        }
    }
}

fn signature_references(node: Node<'_>, params: &HashMap<String, Node<'_>>, parsed: &ParsedFile) -> Set {
    let fields = field_ids(Language::Python);
    let ts = Language::Python.ts_language();
    let mut found = Set::default();
    extend_field_id(node, ts.field_id_for_name("superclasses"), parsed, &mut found);
    extend_field_id(node, ts.field_id_for_name("return_type"), parsed, &mut found);
    for parameter in params.values() {
        extend_field_id(*parameter, fields.value, parsed, &mut found);
        extend_field_id(*parameter, fields.type_field, parsed, &mut found);
    }
    found
}

fn scope_body(node: Node<'_>) -> Node<'_> {
    if COMPREHENSION_KINDS.contains(&node.kind()) {
        node
    } else {
        child_by_field_id(node, field_ids(Language::Python).body).unwrap_or(node)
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
    let local: Set = params.keys().cloned().collect();
    let scan = scan_module_body(scope_body(node), parsed, local);
    let masked: Set = shadowed.union(&scan.local).cloned().collect();
    let mut references: Set = scan.raw_references.difference(&masked).cloned().collect();
    references.extend(nested_references(
        scan.nested,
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
