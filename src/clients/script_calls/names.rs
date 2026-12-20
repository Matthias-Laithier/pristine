use rustc_hash::FxHashSet;
use tree_sitter::Node;

use crate::clients::script_imports::{binding_targets, import_bindings, is_type_only_import};
use crate::clients::syntax::{named_children, node_text};
use crate::syntax::ParsedFile;

use super::{
    BINDING_FIELDS, BOUND_IDENTIFIERS, DECLARATION_FIELDS, LEXICAL_SCOPES, LOCAL_BOUNDARIES, PATTERN_CONTAINERS,
};

pub fn bound_names(parsed: &ParsedFile, pattern: Option<Node<'_>>) -> FxHashSet<String> {
    let mut names = FxHashSet::default();
    let Some(pattern) = pattern else {
        return names;
    };
    let mut pending = vec![pattern];
    while let Some(current) = pending.pop() {
        if BOUND_IDENTIFIERS.contains(&current.kind()) {
            names.insert(node_text(parsed, current).to_string());
            continue;
        }
        pending.extend(children_to_visit(current));
    }
    names
}

fn children_to_visit(current: Node<'_>) -> Vec<Node<'_>> {
    let field = BINDING_FIELDS
        .iter()
        .find(|(kind, _)| *kind == current.kind())
        .map(|(_, field)| *field);
    if let Some(field) = field
        && let Some(child) = current.child_by_field_name(field)
    {
        return vec![child];
    }
    if !PATTERN_CONTAINERS.contains(&current.kind()) {
        return Vec::new();
    }
    let mut children = named_children(current);
    children.reverse();
    children
}

pub fn local_nodes<'t>(_parsed: &ParsedFile, scope: Node<'t>, include_blocks: bool) -> Vec<Node<'t>> {
    let mut pending = named_children(scope);
    let mut nodes = Vec::new();
    while let Some(node) = pending.pop() {
        nodes.push(node);
        let boundary =
            LOCAL_BOUNDARIES.contains(&node.kind()) || (!include_blocks && LEXICAL_SCOPES.contains(&node.kind()));
        if !boundary && node.named_child_count() > 0 {
            pending.extend(named_children(node));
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
    if node.kind() == "import_statement" {
        return if include_imports {
            imported_names(parsed, node)
        } else {
            FxHashSet::default()
        };
    }
    let field = DECLARATION_FIELDS
        .iter()
        .find(|(kind, _)| *kind == node.kind())
        .map(|(_, field)| *field)
        .unwrap_or("");
    bound_names(parsed, node.child_by_field_name(field))
}

pub fn function_var_names(parsed: &ParsedFile, node: Node<'_>) -> FxHashSet<String> {
    let hoisted = node.kind() == "for_in_statement"
        && node
            .child_by_field_name("kind")
            .is_some_and(|kind| node_text(parsed, kind) == "var");
    if hoisted {
        return bound_names(parsed, node.child_by_field_name("left"));
    }
    let declarator = node.kind() == "variable_declarator"
        && node
            .parent()
            .is_some_and(|parent| parent.kind() == "variable_declaration");
    if declarator {
        return bound_names(parsed, node.child_by_field_name("name"));
    }
    FxHashSet::default()
}
