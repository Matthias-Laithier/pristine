use rustc_hash::FxHashSet;
use tree_sitter::Node;

use crate::clients::script_imports::{binding_targets, import_bindings, is_type_only_import};
use crate::clients::syntax::node_text;
use crate::syntax::ParsedFile;
use crate::syntax::fields::{FieldIds, child_by_field_id, field_ids};

use super::{BOUND_IDENTIFIERS, LEXICAL_SCOPES, LOCAL_BOUNDARIES, PATTERN_CONTAINERS};

fn push_named_children<'t>(node: Node<'t>, out: &mut Vec<Node<'t>>) {
    let mut cursor = node.walk();
    if !cursor.goto_first_child() {
        return;
    }
    loop {
        let child = cursor.node();
        if child.is_named() {
            out.push(child);
        }
        if !cursor.goto_next_sibling() {
            break;
        }
    }
}

fn binding_field(kind: &str, fields: &FieldIds) -> Option<Option<std::num::NonZeroU16>> {
    match kind {
        "pair_pattern" => Some(fields.value),
        "assignment_pattern" | "object_assignment_pattern" => Some(fields.left),
        "required_parameter" | "optional_parameter" => Some(fields.pattern),
        _ => None,
    }
}

fn declaration_field(kind: &str, fields: &FieldIds) -> Option<std::num::NonZeroU16> {
    match kind {
        "variable_declarator" | "function_declaration" | "class_declaration" | "abstract_class_declaration" => {
            fields.name
        }
        "assignment_expression" => fields.left,
        _ => None,
    }
}

fn push_pattern_children<'t>(current: Node<'t>, kind: &str, fields: &FieldIds, pending: &mut Vec<Node<'t>>) {
    if let Some(field) = binding_field(kind, fields) {
        if let Some(child) = child_by_field_id(current, field) {
            pending.push(child);
        }
        return;
    }
    if PATTERN_CONTAINERS.contains(&kind) {
        push_named_children(current, pending);
    }
}

pub fn bound_names(parsed: &ParsedFile, pattern: Option<Node<'_>>) -> FxHashSet<String> {
    let mut names = FxHashSet::default();
    let Some(pattern) = pattern else {
        return names;
    };
    let fields = field_ids(parsed.language);
    let mut pending = vec![pattern];
    while let Some(current) = pending.pop() {
        let kind = parsed.kind_of(current);
        if BOUND_IDENTIFIERS.contains(&kind) {
            names.insert(node_text(parsed, current).to_string());
            continue;
        }
        push_pattern_children(current, kind, fields, &mut pending);
    }
    names
}

pub fn local_nodes<'t>(parsed: &ParsedFile, scope: Node<'t>, include_blocks: bool) -> Vec<Node<'t>> {
    let mut pending = Vec::new();
    push_named_children(scope, &mut pending);
    let mut nodes = Vec::new();
    while let Some(node) = pending.pop() {
        nodes.push(node);
        let kind = parsed.kind_of(node);
        let boundary = LOCAL_BOUNDARIES.contains(&kind) || (!include_blocks && LEXICAL_SCOPES.contains(&kind));
        if !boundary && node.named_child_count() > 0 {
            push_named_children(node, &mut pending);
        }
    }
    nodes
}

pub fn imported_names(parsed: &ParsedFile, statement: Node<'_>) -> FxHashSet<String> {
    if is_type_only_import(statement) {
        return FxHashSet::default();
    }
    import_bindings(statement)
        .into_iter()
        .flat_map(|binding| binding_targets(parsed, binding, "", true))
        .map(|(name, _)| name)
        .collect()
}

pub fn declaration_names(parsed: &ParsedFile, node: Node<'_>, include_imports: bool) -> FxHashSet<String> {
    let kind = parsed.kind_of(node);
    if kind == "import_statement" {
        return if include_imports {
            imported_names(parsed, node)
        } else {
            FxHashSet::default()
        };
    }
    let Some(field) = declaration_field(kind, field_ids(parsed.language)) else {
        return FxHashSet::default();
    };
    bound_names(parsed, child_by_field_id(node, Some(field)))
}

pub fn function_var_names(parsed: &ParsedFile, node: Node<'_>) -> FxHashSet<String> {
    let kind = parsed.kind_of(node);
    let fields = field_ids(parsed.language);
    if kind == "for_in_statement"
        && child_by_field_id(node, fields.kind).is_some_and(|kw| node_text(parsed, kw) == "var")
    {
        return bound_names(parsed, child_by_field_id(node, fields.left));
    }
    let declarator = kind == "variable_declarator"
        && node
            .parent()
            .is_some_and(|parent| parsed.kind_of(parent) == "variable_declaration");
    if declarator {
        return bound_names(parsed, child_by_field_id(node, fields.name));
    }
    FxHashSet::default()
}
