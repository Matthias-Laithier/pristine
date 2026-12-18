use tree_sitter::Node;

use crate::clients::syntax::string_content;
use crate::clients::syntax::{named_children, node_text};
use crate::syntax::ParsedFile;

use super::{CalledReferences, is_type_only_import};

pub fn import_bindings(statement: Node<'_>) -> Vec<Node<'_>> {
    let mut cursor = statement.walk();
    let clause = statement
        .named_children(&mut cursor)
        .find(|child| child.kind() == "import_clause");
    clause.map(named_children).unwrap_or_default()
}

pub fn bound_name(parsed: &ParsedFile, binding: Node<'_>) -> String {
    if binding.kind() == "namespace_import" {
        return named_children(binding)
            .into_iter()
            .next()
            .map(|node| node_text(parsed, node).to_string())
            .unwrap_or_default();
    }
    node_text(parsed, binding).to_string()
}

pub fn binding_targets(
    parsed: &ParsedFile,
    binding: Node<'_>,
    source: &str,
    runtime_only: bool,
) -> Vec<(String, String)> {
    match binding.kind() {
        "named_imports" => named_binding_targets(parsed, binding, source, runtime_only),
        "namespace_import" => vec![(bound_name(parsed, binding), source.to_string())],
        _ => vec![(bound_name(parsed, binding), format!("{source}/default"))],
    }
}

fn named_binding_targets(
    parsed: &ParsedFile,
    binding: Node<'_>,
    source: &str,
    runtime_only: bool,
) -> Vec<(String, String)> {
    named_children(binding)
        .into_iter()
        .filter(|specifier| !runtime_only || !is_type_only_import(*specifier))
        .map(|specifier| {
            let name = specifier
                .child_by_field_name("name")
                .map(|name| node_text(parsed, name))
                .unwrap_or("");
            let local = specifier
                .child_by_field_name("alias")
                .map(|alias| node_text(parsed, alias))
                .unwrap_or(name);
            (local.to_string(), format!("{source}/{name}"))
        })
        .collect()
}

pub fn named_import_targets(
    parsed: &ParsedFile,
    source: &str,
    named_imports: Node<'_>,
    called: &CalledReferences,
) -> Vec<String> {
    named_children(named_imports)
        .into_iter()
        .filter(|specifier| !is_type_only_import(*specifier))
        .filter(|specifier| {
            let local = specifier
                .child_by_field_name("alias")
                .or_else(|| specifier.child_by_field_name("name"));
            called.calls_export(local.map(|node| node_text(parsed, node)).unwrap_or(""))
        })
        .filter_map(|specifier| {
            let name = specifier.child_by_field_name("name")?;
            Some(format!("{source}/{}", node_text(parsed, name)))
        })
        .collect()
}

pub fn script_import_targets(parsed: &ParsedFile, statement: Node<'_>, called: &CalledReferences) -> Vec<String> {
    let Some(source) = string_content(parsed, statement.child_by_field_name("source")) else {
        return Vec::new();
    };
    if is_type_only_import(statement) {
        return Vec::new();
    }
    let mut targets = Vec::new();
    for binding in import_bindings(statement) {
        if binding.kind() == "named_imports" {
            targets.extend(named_import_targets(parsed, &source, binding, called));
        } else if called.calls_into_module(&bound_name(parsed, binding)) {
            targets.push(source.clone());
        }
    }
    targets
}
