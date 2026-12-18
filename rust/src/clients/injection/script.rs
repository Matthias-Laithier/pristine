use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use crate::clients::injection::matching::{InjectedClient, RECEIVER, called_injections, dotted_path};
use crate::clients::libraries::{SCRIPT_ENTRY_POINTS, script_entry_prefixes};
use crate::clients::script_imports::{binding_targets, import_bindings};
use crate::clients::syntax::string_content;
use crate::clients::syntax::{ancestors, named_children, node_text, own_nodes, typed_nodes};
use crate::syntax::{ParsedFile, line_of};

pub const PARAMETER_KINDS: &[&str] = &["required_parameter", "optional_parameter"];
pub const PROPERTY_MODIFIERS: &[&str] = &["accessibility_modifier", "readonly", "override_modifier"];
pub const CLASS_KINDS: &[&str] = &["class_declaration", "abstract_class_declaration", "class"];
pub const TYPE_NAME_KINDS: &[&str] = &["type_identifier", "nested_type_identifier"];
pub const WRAPPER_KINDS: &[&str] = &["type_annotation", "union_type", "parenthesized_type"];
pub const GENERIC_KIND: &str = "generic_type";
pub const FIELD_KIND: &str = "public_field_definition";
pub const THIS: &str = "this";

pub fn type_bindings(parsed: &ParsedFile) -> FxHashMap<String, String> {
    let mut bindings = FxHashMap::default();
    for statement in typed_nodes(parsed, &["import_statement"]) {
        let Some(module) = string_content(parsed, statement.child_by_field_name("source")) else {
            continue;
        };
        add_statement_bindings(parsed, statement, &module, &mut bindings);
    }
    bindings
}

fn add_statement_bindings(
    parsed: &ParsedFile,
    statement: Node<'_>,
    module: &str,
    bindings: &mut FxHashMap<String, String>,
) {
    for binding in import_bindings(statement) {
        bindings.extend(binding_targets(parsed, binding, module, false));
    }
}

pub fn type_names(parsed: &ParsedFile, annotation: Node<'_>) -> Vec<String> {
    let mut names = Vec::new();
    let mut pending = vec![annotation];
    while let Some(current) = pending.pop() {
        let kind = current.kind();
        if WRAPPER_KINDS.contains(&kind) {
            pending.extend(named_children(current).into_iter().rev());
        } else if kind == GENERIC_KIND {
            pending.extend(current.child_by_field_name("name"));
        } else if TYPE_NAME_KINDS.contains(&kind) {
            names.push(node_text(parsed, current).to_string());
        }
    }
    names
}

pub fn qualified_type(name: &str, bindings: &FxHashMap<String, String>) -> Option<String> {
    let (head, rest) = name.split_once('.').unwrap_or((name, ""));
    let base = bindings.get(head)?;
    Some(if rest.is_empty() {
        base.clone()
    } else {
        format!("{base}/{rest}")
    })
}

pub fn entry_point(
    parsed: &ParsedFile,
    annotation: Option<Node<'_>>,
    bindings: &FxHashMap<String, String>,
) -> Option<String> {
    let entry_points = &*SCRIPT_ENTRY_POINTS;
    type_names(parsed, annotation?)
        .into_iter()
        .filter_map(|name| qualified_type(&name, bindings))
        .find(|name| entry_points.contains(name.as_str()))
}

pub fn owning_class(node: Node<'_>) -> Option<Node<'_>> {
    ancestors(node)
        .into_iter()
        .find(|ancestor| CLASS_KINDS.contains(&ancestor.kind()))
}

pub fn parameter_injections<'t>(parsed: &'t ParsedFile, parameter: Node<'t>, client: &str) -> Vec<InjectedClient<'t>> {
    let name = parameter
        .child_by_field_name("pattern")
        .filter(|name| name.kind() == "identifier");
    let Some(name) = name else {
        return Vec::new();
    };
    let Some(function) = parameter.parent().and_then(|parent| parent.parent()) else {
        return Vec::new();
    };
    let parameter_name = node_text(parsed, name).to_string();
    let line = line_of(parameter);
    let mut found = vec![InjectedClient {
        scope: function,
        path: vec![parameter_name.clone()],
        entry_point: client.to_string(),
        line,
    }];
    found.extend(property_injection(parameter, function, parameter_name, client, line));
    found
}

fn property_injection<'t>(
    parameter: Node<'t>,
    function: Node<'t>,
    parameter_name: String,
    client: &str,
    line: usize,
) -> Option<InjectedClient<'t>> {
    let owner = owning_class(function)?;
    let mut cursor = parameter.walk();
    let is_property = parameter
        .children(&mut cursor)
        .any(|child| PROPERTY_MODIFIERS.contains(&child.kind()));
    is_property.then(|| InjectedClient {
        scope: owner,
        path: vec![RECEIVER.to_string(), parameter_name],
        entry_point: client.to_string(),
        line,
    })
}

pub fn field_injections<'t>(parsed: &'t ParsedFile, field: Node<'t>, client: &str) -> Vec<InjectedClient<'t>> {
    let name = field
        .child_by_field_name("name")
        .filter(|name| name.kind() == "property_identifier");
    let Some(name) = name else {
        return Vec::new();
    };
    let Some(owner) = owning_class(field) else {
        return Vec::new();
    };
    vec![InjectedClient {
        scope: owner,
        path: vec![RECEIVER.to_string(), node_text(parsed, name).to_string()],
        entry_point: client.to_string(),
        line: line_of(field),
    }]
}

pub fn script_injections<'t>(parsed: &'t ParsedFile) -> Vec<InjectedClient<'t>> {
    let bindings = type_bindings(parsed);
    let prefixes = script_entry_prefixes();
    if !bindings.values().any(|value| prefixes.contains(value)) {
        return Vec::new();
    }
    let mut kinds: Vec<&str> = PARAMETER_KINDS.to_vec();
    kinds.push(FIELD_KIND);
    typed_nodes(parsed, &kinds)
        .into_iter()
        .flat_map(|node| {
            let Some(client) = entry_point(parsed, node.child_by_field_name("type"), &bindings) else {
                return Vec::new();
            };
            if PARAMETER_KINDS.contains(&node.kind()) {
                parameter_injections(parsed, node, &client)
            } else {
                field_injections(parsed, node, &client)
            }
        })
        .collect()
}

pub fn callee_paths(parsed: &ParsedFile, scope: Node<'_>) -> FxHashSet<Vec<String>> {
    let mut paths = FxHashSet::default();
    for node in own_nodes(parsed, scope, CLASS_KINDS) {
        if node.kind() != "call_expression" {
            continue;
        }
        let Some(mut path) = dotted_path(parsed, node.child_by_field_name("function")) else {
            continue;
        };
        if path.first().map(String::as_str) == Some(THIS) {
            path[0] = RECEIVER.to_string();
        }
        paths.insert(path);
    }
    paths
}

pub fn script_injected_clients(parsed: &ParsedFile) -> Vec<(String, usize)> {
    let injections = script_injections(parsed);
    called_injections(injections, |scope| callee_paths(parsed, scope))
}

#[cfg(test)]
#[path = "script_tests.rs"]
mod tests;
