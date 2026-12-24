use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use super::{SCRIPT_TEST_GLOBALS, SCRIPT_TEST_SCOPES, script_imported_names};
use crate::syntax::fields::{child_by_field_id, field_ids};
use crate::syntax::python_scopes::own_nodes;
use crate::syntax::{FUNCTION_KINDS, ParsedFile, named_children};

const BINDING_KINDS: &[&str] = &[
    "import_statement",
    "variable_declarator",
    "function_declaration",
    "class_declaration",
    "required_parameter",
    "optional_parameter",
    "arrow_function",
    "assignment_expression",
    "augmented_assignment_expression",
];
const VAR_KINDS: &[&str] = &["variable_declarator", "for_in_statement"];
const LOCAL_BOUNDARIES: &[&str] = &[
    "function_definition",
    "function_declaration",
    "generator_function_declaration",
    "method_definition",
    "class_declaration",
    "abstract_class_declaration",
    "class",
];
const BINDING_FIELDS: &[(&str, &str)] = &[
    ("pair_pattern", "value"),
    ("assignment_pattern", "left"),
    ("required_parameter", "pattern"),
    ("optional_parameter", "pattern"),
    ("object_assignment_pattern", "left"),
];
const PATTERN_CONTAINERS: &[&str] = &["object_pattern", "array_pattern", "rest_pattern", "formal_parameters"];
const BOUND_IDENTIFIERS: &[&str] = &["identifier", "shorthand_property_identifier_pattern", "type_identifier"];

fn binding_child<'a>(parsed: &ParsedFile, node: Node<'a>, field: &str) -> Option<Node<'a>> {
    let fields = field_ids(parsed.language);
    fields
        .get(field)
        .map_or_else(|| node.child_by_field_name(field), |id| child_by_field_id(node, id))
}

fn collect_bound_names(parsed: &ParsedFile, current: Node<'_>, names: &mut FxHashSet<String>) {
    if BOUND_IDENTIFIERS.contains(&current.kind()) {
        names.insert(parsed.node_text(current).to_string());
        return;
    }
    if let Some((_, field)) = BINDING_FIELDS.iter().find(|(kind, _)| *kind == current.kind())
        && let Some(child) = binding_child(parsed, current, field)
    {
        collect_bound_names(parsed, child, names);
        return;
    }
    if !PATTERN_CONTAINERS.contains(&current.kind()) {
        return;
    }
    for child in named_children(current) {
        collect_bound_names(parsed, child, names);
    }
}

fn bound_names(parsed: &ParsedFile, pattern: Option<Node<'_>>) -> FxHashSet<String> {
    let mut names = FxHashSet::default();
    if let Some(pattern) = pattern {
        collect_bound_names(parsed, pattern, &mut names);
    }
    names
}

fn declared_loop_names(parsed: &ParsedFile, node: Node<'_>) -> FxHashSet<String> {
    let fields = field_ids(parsed.language);
    let declared =
        child_by_field_id(node, fields.kind).is_some_and(|kind| matches!(parsed.node_text(kind), "let" | "const"));
    match declared {
        true => bound_names(parsed, child_by_field_id(node, fields.left)),
        false => FxHashSet::default(),
    }
}

fn bound_by(parsed: &ParsedFile, node: Node<'_>) -> FxHashSet<String> {
    let fields = field_ids(parsed.language);
    match node.kind() {
        "assignment_expression" | "augmented_assignment_expression" => child_by_field_id(node, fields.left)
            .filter(|target| target.kind() == "identifier")
            .map(|target| [parsed.node_text(target).to_string()].into_iter().collect())
            .unwrap_or_default(),
        "for_in_statement" => declared_loop_names(parsed, node),
        "variable_declarator" | "function_declaration" | "class_declaration" => {
            bound_names(parsed, child_by_field_id(node, fields.name))
        }
        "required_parameter" | "optional_parameter" => bound_names(parsed, child_by_field_id(node, fields.pattern)),
        "arrow_function" | "catch_clause" => bound_names(parsed, child_by_field_id(node, fields.parameter)),
        _ => FxHashSet::default(),
    }
}

fn function_var_names(parsed: &ParsedFile, node: Node<'_>) -> FxHashSet<String> {
    let fields = field_ids(parsed.language);
    let hoisted = node.kind() == "for_in_statement"
        && child_by_field_id(node, fields.kind).is_some_and(|kind| parsed.node_text(kind) == "var");
    if hoisted {
        return bound_names(parsed, child_by_field_id(node, fields.left));
    }
    let declarator = node.kind() == "variable_declarator"
        && node
            .parent()
            .is_some_and(|parent| parent.kind() == "variable_declaration");
    if declarator {
        return bound_names(parsed, child_by_field_id(node, fields.name));
    }
    FxHashSet::default()
}

fn is_relevant(imports: &FxHashMap<String, String>, name: &str) -> bool {
    SCRIPT_TEST_GLOBALS.contains(&name) || imports.contains_key(name)
}

fn record_shadow(
    imports: &FxHashMap<String, String>,
    bindings: &mut FxHashMap<String, Option<String>>,
    names: FxHashSet<String>,
) {
    for name in names {
        if is_relevant(imports, &name) {
            bindings.insert(name, None);
        }
    }
}

pub(super) fn scope_bindings(
    parsed: &ParsedFile,
    scope: Node<'_>,
    imports: &FxHashMap<String, String>,
) -> FxHashMap<String, Option<String>> {
    let mut bindings: FxHashMap<String, Option<String>> = FxHashMap::default();
    let owned = own_nodes(scope, SCRIPT_TEST_SCOPES, Some(BINDING_KINDS));
    for node in owned.iter().filter(|node| node.kind() == "import_statement") {
        for (name, target) in script_imported_names(parsed, *node) {
            bindings.entry(name).or_insert(Some(target));
        }
    }
    for node in owned.iter().filter(|node| node.kind() != "import_statement") {
        record_shadow(imports, &mut bindings, bound_by(parsed, *node));
    }
    record_shadow(imports, &mut bindings, bound_by(parsed, scope));
    if FUNCTION_KINDS.contains(&scope.kind()) || scope.kind() == "program" {
        for node in own_nodes(scope, LOCAL_BOUNDARIES, Some(VAR_KINDS)) {
            record_shadow(imports, &mut bindings, function_var_names(parsed, node));
        }
    }
    bindings
}
