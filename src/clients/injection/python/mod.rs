use std::sync::LazyLock;

use rustc_hash::FxHashMap;
use tree_sitter::Node;

use crate::clients::injection::matching::{InjectedClient, RECEIVER, called_injections};
use crate::clients::libraries::{PYTHON_ENTRY_POINTS, python_entry_prefixes};
use crate::clients::syntax::{CLASS_KIND, import_bindings, named_children, node_text, qualified_callee, typed_nodes};
use crate::syntax::{FUNCTION_KINDS, ParsedFile, line_of};

pub const PARAMETER_KINDS: &[&str] = &["typed_parameter", "typed_default_parameter"];
pub const WRAPPER_KINDS: &[&str] = &[
    "type",
    "binary_operator",
    "union_type",
    "parenthesized_expression",
    "type_parameter",
    "type_parameters",
];
pub const GENERIC_KIND: &str = "generic_type";
pub const OPTIONAL_OR_UNION: &[&str] = &["typing.Optional", "typing.Union"];
pub const CLASS_STOP: &[&str] = &[CLASS_KIND];

static NESTED_SCOPES: LazyLock<Vec<&'static str>> = LazyLock::new(|| {
    let mut scopes: Vec<&'static str> = FUNCTION_KINDS.to_vec();
    scopes.push(CLASS_KIND);
    scopes
});

mod receivers;

pub use receivers::{attribute_target, callee_paths, owning_class, receiver_attribute, receiver_stores};

pub struct PythonInjections {
    bindings: FxHashMap<String, String>,
    has_candidates: bool,
}

impl PythonInjections {
    pub fn new(parsed: &ParsedFile) -> Self {
        let bindings = import_bindings(parsed);
        let prefixes = python_entry_prefixes();
        let has_candidates = bindings.values().any(|value| prefixes.contains(value));
        Self {
            bindings,
            has_candidates,
        }
    }

    fn generic_args<'t>(&self, parsed: &ParsedFile, node: Node<'t>) -> Option<Vec<Node<'t>>> {
        if node.kind() == GENERIC_KIND && node.named_child_count() > 0 {
            let mut children = named_children(node);
            let head = qualified_callee(node_text(parsed, children[0]), &self.bindings).unwrap_or_default();
            return OPTIONAL_OR_UNION
                .contains(&head.as_str())
                .then(|| children.split_off(1));
        }
        if node.kind() != "subscript" {
            return None;
        }
        let head = node
            .child_by_field_name("value")
            .map(|value| qualified_callee(node_text(parsed, value), &self.bindings).unwrap_or_default())
            .unwrap_or_default();
        if !OPTIONAL_OR_UNION.contains(&head.as_str()) {
            return None;
        }
        let mut cursor = node.walk();
        Some(node.children_by_field_name("subscript", &mut cursor).collect())
    }

    pub fn members<'t>(&self, parsed: &ParsedFile, annotation: Node<'t>) -> Vec<Node<'t>> {
        let mut found = Vec::new();
        let mut pending = vec![annotation];
        while let Some(current) = pending.pop() {
            if WRAPPER_KINDS.contains(&current.kind()) {
                pending.extend(named_children(current).into_iter().rev());
            } else if let Some(children) = self.generic_args(parsed, current) {
                pending.extend(children.into_iter().rev());
            } else {
                found.push(current);
            }
        }
        found
    }

    pub fn entry_point(&self, parsed: &ParsedFile, annotation: Option<Node<'_>>) -> Option<String> {
        let entry_points = &*PYTHON_ENTRY_POINTS;
        self.members(parsed, annotation?)
            .into_iter()
            .filter_map(|member| qualified_callee(node_text(parsed, member), &self.bindings))
            .find(|name| entry_points.contains(name.as_str()))
    }

    pub fn parameters<'t>(&self, parsed: &'t ParsedFile, parameter: Node<'t>) -> Vec<InjectedClient<'t>> {
        let Some(entry_point) = self.entry_point(parsed, parameter.child_by_field_name("type")) else {
            return Vec::new();
        };
        let name = parameter
            .child_by_field_name("name")
            .or_else(|| named_children(parameter).into_iter().next())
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
            entry_point: entry_point.clone(),
            line,
        }];
        found.extend(stored_injections(parsed, function, &parameter_name, &entry_point, line));
        found
    }

    pub fn attributes<'t>(&self, parsed: &'t ParsedFile, assignment: Node<'t>) -> Vec<InjectedClient<'t>> {
        let Some(entry_point) = self.entry_point(parsed, assignment.child_by_field_name("type")) else {
            return Vec::new();
        };
        attribute_target(parsed, assignment)
            .map(|(owner, attribute)| InjectedClient {
                scope: owner,
                path: vec![RECEIVER.to_string(), attribute],
                entry_point,
                line: line_of(assignment),
            })
            .into_iter()
            .collect()
    }

    pub fn injections<'t>(&self, parsed: &'t ParsedFile) -> Vec<InjectedClient<'t>> {
        if !self.has_candidates {
            return Vec::new();
        }
        let mut kinds: Vec<&str> = PARAMETER_KINDS.to_vec();
        kinds.push("assignment");
        typed_nodes(parsed, &kinds)
            .into_iter()
            .flat_map(|node| {
                if PARAMETER_KINDS.contains(&node.kind()) {
                    self.parameters(parsed, node)
                } else {
                    self.attributes(parsed, node)
                }
            })
            .collect()
    }
}

fn stored_injections<'t>(
    parsed: &'t ParsedFile,
    function: Node<'t>,
    parameter_name: &str,
    entry_point: &str,
    line: usize,
) -> Vec<InjectedClient<'t>> {
    receiver_stores(parsed, function)
        .into_iter()
        .filter(|(_, _, value)| value.is_some_and(|value| node_text(parsed, value) == parameter_name))
        .map(|(owner, attribute, _)| InjectedClient {
            scope: owner,
            path: vec![RECEIVER.to_string(), attribute],
            entry_point: entry_point.to_string(),
            line,
        })
        .collect()
}

pub fn python_injected_clients(parsed: &ParsedFile) -> Vec<(String, usize)> {
    let injections = PythonInjections::new(parsed);
    let candidates = injections.injections(parsed);
    called_injections(candidates, |scope| callee_paths(parsed, scope))
}

#[cfg(test)]
mod tests;
