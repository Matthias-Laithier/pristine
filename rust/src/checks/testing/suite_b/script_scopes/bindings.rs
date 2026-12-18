use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use crate::clients::literals::string_content;
use crate::clients::script_calls::{LOCAL_BOUNDARIES, bound_names, function_var_names};
use crate::clients::script_imports::{binding_targets, import_bindings as script_import_bindings};
use crate::syntax::python_scopes::own_nodes;
use crate::syntax::{FUNCTION_KINDS, ParsedFile};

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
pub(crate) const SCOPES: &[&str] = &[
    "function_definition",
    "function_declaration",
    "generator_function_declaration",
    "method_definition",
    "lambda",
    "arrow_function",
    "function_expression",
    "statement_block",
    "catch_clause",
    "for_statement",
    "for_in_statement",
    "program",
];

fn member_value(module: &str, is_named: bool, target: &str) -> String {
    if !is_named {
        return module.to_string();
    }
    let name = target
        .strip_prefix(module)
        .and_then(|rest| rest.strip_prefix('/'))
        .unwrap_or(target);
    format!("{module}.{name}")
}

fn merge_binding(parsed: &ParsedFile, binding: Node<'_>, module: &str, members: &mut FxHashMap<String, String>) {
    let is_named = binding.kind() == "named_imports";
    for (local, target) in binding_targets(parsed, binding, module, false) {
        members
            .entry(local)
            .or_insert_with(|| member_value(module, is_named, &target));
    }
}

pub(crate) fn imported_names(parsed: &ParsedFile, statement: Node<'_>) -> FxHashMap<String, String> {
    let module = string_content(parsed, statement.child_by_field_name("source")).unwrap_or_default();
    let mut members = FxHashMap::default();
    for binding in script_import_bindings(statement) {
        merge_binding(parsed, binding, &module, &mut members);
    }
    members
}

fn declared_loop_names(parsed: &ParsedFile, node: Node<'_>) -> FxHashSet<String> {
    let declared = node
        .child_by_field_name("kind")
        .is_some_and(|kind| matches!(parsed.node_text(kind), "let" | "const"));
    match declared {
        true => bound_names(parsed, node.child_by_field_name("left")),
        false => FxHashSet::default(),
    }
}

fn bound_by(parsed: &ParsedFile, node: Node<'_>) -> FxHashSet<String> {
    match node.kind() {
        "assignment_expression" | "augmented_assignment_expression" => node
            .child_by_field_name("left")
            .filter(|target| target.kind() == "identifier")
            .map(|target| [parsed.node_text(target).to_string()].into_iter().collect())
            .unwrap_or_default(),
        "for_in_statement" => declared_loop_names(parsed, node),
        "variable_declarator" | "function_declaration" | "class_declaration" => {
            bound_names(parsed, node.child_by_field_name("name"))
        }
        "required_parameter" | "optional_parameter" => bound_names(parsed, node.child_by_field_name("pattern")),
        "arrow_function" | "catch_clause" => bound_names(parsed, node.child_by_field_name("parameter")),
        _ => FxHashSet::default(),
    }
}

fn merge_imports(parsed: &ParsedFile, node: Node<'_>, bindings: &mut FxHashMap<String, Option<String>>) {
    for (name, target) in imported_names(parsed, node) {
        bindings.entry(name).or_insert(Some(target));
    }
}

fn shadow_names(parsed: &ParsedFile, node: Node<'_>, bindings: &mut FxHashMap<String, Option<String>>) {
    for name in bound_by(parsed, node) {
        bindings.insert(name, None);
    }
}

pub(crate) fn scope_bindings(parsed: &ParsedFile, scope: Node<'_>) -> FxHashMap<String, Option<String>> {
    let mut bindings: FxHashMap<String, Option<String>> = FxHashMap::default();
    for node in own_nodes(scope, SCOPES, Some(BINDING_KINDS)) {
        match node.kind() == "import_statement" {
            true => merge_imports(parsed, node, &mut bindings),
            false => shadow_names(parsed, node, &mut bindings),
        }
    }
    if !FUNCTION_KINDS.contains(&scope.kind()) && scope.kind() != "program" {
        return bindings;
    }
    for node in own_nodes(scope, LOCAL_BOUNDARIES, Some(VAR_KINDS)) {
        for name in function_var_names(parsed, node) {
            bindings.insert(name, None);
        }
    }
    bindings
}
