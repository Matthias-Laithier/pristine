use rustc_hash::FxHashMap;
use tree_sitter::Node;

use crate::clients::script_imports::{binding_targets, import_bindings, is_type_only_import};
use crate::clients::syntax::string_content;
use crate::clients::syntax::{node_text, typed_nodes};
use crate::syntax::fields::{child_by_field_id, field_ids};
use crate::syntax::{FUNCTION_KINDS, ParsedFile};

pub const LEXICAL_SCOPES: &[&str] = &[
    "program",
    "statement_block",
    "catch_clause",
    "for_statement",
    "for_in_statement",
    "switch_body",
];

pub const BINDING_FIELDS: &[(&str, &str)] = &[
    ("pair_pattern", "value"),
    ("assignment_pattern", "left"),
    ("required_parameter", "pattern"),
    ("optional_parameter", "pattern"),
    ("object_assignment_pattern", "left"),
];

pub const DECLARATION_FIELDS: &[(&str, &str)] = &[
    ("variable_declarator", "name"),
    ("assignment_expression", "left"),
    ("function_declaration", "name"),
    ("class_declaration", "name"),
    ("abstract_class_declaration", "name"),
];

pub const SCOPE_PARAM_FIELDS: &[(&str, &str)] = &[("catch_clause", "parameter"), ("for_in_statement", "left")];

pub const LOCAL_BOUNDARIES: &[&str] = &[
    "function_definition",
    "function_declaration",
    "generator_function_declaration",
    "method_definition",
    "class_declaration",
    "abstract_class_declaration",
    "class",
];

pub const VAR_SCOPES: &[&str] = &[
    "function_definition",
    "function_declaration",
    "generator_function_declaration",
    "method_definition",
    "lambda",
    "arrow_function",
    "function_expression",
    "program",
];

pub const PATTERN_CONTAINERS: &[&str] = &["object_pattern", "array_pattern", "rest_pattern", "formal_parameters"];

pub const BOUND_IDENTIFIERS: &[&str] = &["identifier", "shorthand_property_identifier_pattern", "type_identifier"];

mod names;
mod scopes;

pub use names::{bound_names, declaration_names, function_var_names, imported_names, local_nodes};
pub use scopes::{ScriptScopes, scope_names};

pub fn script_bindings(parsed: &ParsedFile) -> FxHashMap<String, String> {
    let mut targets: FxHashMap<String, String> = FxHashMap::default();
    let source_field = field_ids(parsed.language).source;
    for statement in typed_nodes(parsed, &["import_statement"]) {
        let Some(source) = string_content(parsed, child_by_field_id(statement, source_field)) else {
            continue;
        };
        if is_type_only_import(statement) {
            continue;
        }
        for binding in import_bindings(statement) {
            targets.extend(binding_targets(parsed, binding, &source, true));
        }
    }
    targets
}

pub fn enclosing_function(node: Node<'_>) -> Option<Node<'_>> {
    std::iter::successors(node.parent(), |ancestor| ancestor.parent())
        .find(|ancestor| FUNCTION_KINDS.contains(&ancestor.kind()))
}

pub fn qualified_script_call(
    parsed: &ParsedFile,
    call: Node<'_>,
    bindings: &FxHashMap<String, String>,
    scopes: &mut ScriptScopes,
) -> Option<String> {
    let fn_field = field_ids(parsed.language).function;
    let callee = child_by_field_id(call, fn_field)
        .map(|function| node_text(parsed, function))
        .unwrap_or("");
    let (head, tail) = callee.split_once('.').unwrap_or((callee, ""));
    let target = bindings.get(head)?;
    if scopes.is_shadowed(parsed, call, head, false) {
        return None;
    }
    let suffix = tail.replace('.', "/");
    Some(if tail.is_empty() {
        target.clone()
    } else {
        format!("{target}/{suffix}")
    })
}

#[cfg(test)]
mod tests;
