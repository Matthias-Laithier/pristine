use rustc_hash::FxHashSet;
use tree_sitter::Node;

use crate::clients::syntax::string_content;
use crate::clients::syntax::{compact_text, dotted_prefixes, named_children, node_text, typed_nodes};
use crate::syntax::{ParsedFile, line_of};

pub const SCRIPT_LOADER_NAMES: &[&str] = &["require", "import"];
pub const THROW_KIND: &str = "throw_statement";
pub const DECLARATOR_KIND: &str = "variable_declarator";
pub const BINDING_KINDS: &[&str] = &["identifier", "shorthand_property_identifier_pattern"];

mod bindings;

pub use bindings::{binding_targets, bound_name, import_bindings, named_import_targets, script_import_targets};

fn calling_kind(node: Node<'_>) -> Option<&'static str> {
    match node.kind() {
        "call_expression" => Some("function"),
        "new_expression" => Some("constructor"),
        _ => None,
    }
}

#[derive(Debug, Clone, Default)]
pub struct CalledReferences {
    pub callees: FxHashSet<String>,
    pub receivers: FxHashSet<String>,
}

impl CalledReferences {
    pub fn calls_export(&self, name: &str) -> bool {
        self.callees.contains(name)
    }

    pub fn calls_into_module(&self, name: &str) -> bool {
        self.receivers.contains(name)
    }
}

pub fn called_references(parsed: &ParsedFile) -> CalledReferences {
    let mut callees = FxHashSet::default();
    let mut receivers = FxHashSet::default();
    for call in typed_nodes(parsed, &["call_expression", "new_expression"]) {
        let thrown = call.parent().is_some_and(|parent| parent.kind() == THROW_KIND);
        if thrown {
            continue;
        }
        let Some(field) = calling_kind(call) else {
            continue;
        };
        let callee = compact_text(parsed, call.child_by_field_name(field));
        receivers.extend(dotted_prefixes(callee.split('(').next().unwrap_or("")));
        callees.insert(callee);
    }
    CalledReferences { callees, receivers }
}

pub fn is_type_only_import(statement: Node<'_>) -> bool {
    let mut cursor = statement.walk();
    statement.children(&mut cursor).any(|child| child.kind() == "type")
}

fn loader_source(parsed: &ParsedFile, call: Node<'_>) -> Option<String> {
    if !SCRIPT_LOADER_NAMES.contains(&node_text(parsed, call.child_by_field_name("function")?)) {
        return None;
    }
    let arguments = call.child_by_field_name("arguments")?;
    if arguments.named_child_count() != 1 {
        return None;
    }
    string_content(parsed, named_children(arguments).into_iter().next())
}

fn matches_packages(module: &str, packages: Option<&FxHashSet<String>>) -> bool {
    let Some(packages) = packages else {
        return true;
    };
    packages.contains(module)
        || module
            .match_indices('/')
            .any(|(index, _)| packages.contains(&module[..index]))
}

fn candidate_source(parsed: &ParsedFile, node: Node<'_>) -> Option<String> {
    if node.kind() == "import_statement" {
        return (!is_type_only_import(node))
            .then(|| string_content(parsed, node.child_by_field_name("source")))
            .flatten();
    }
    loader_source(parsed, node)
}

pub fn is_used_load(parsed: &ParsedFile, call: Node<'_>, called: &CalledReferences) -> bool {
    let declarator = call.parent();
    let declared = declarator
        .filter(|declarator| declarator.kind() == DECLARATOR_KIND)
        .and_then(|declarator| declarator.child_by_field_name("name"));
    let Some(declared) = declared else {
        return false;
    };
    if declared.kind() == "identifier" {
        return called.calls_into_module(node_text(parsed, declared));
    }
    let mut pending = vec![declared];
    while let Some(node) = pending.pop() {
        if BINDING_KINDS.contains(&node.kind()) && called.calls_export(node_text(parsed, node)) {
            return true;
        }
        pending.extend(named_children(node));
    }
    false
}

fn modules_for(parsed: &ParsedFile, node: Node<'_>, module: String, called: &CalledReferences) -> Vec<String> {
    if node.kind() != "import_statement" {
        return is_used_load(parsed, node, called)
            .then_some(module)
            .into_iter()
            .collect();
    }
    script_import_targets(parsed, node, called)
}

pub fn script_import_modules(parsed: &ParsedFile, packages: Option<&FxHashSet<String>>) -> Vec<(String, usize)> {
    let candidates: Vec<(Node<'_>, String)> = typed_nodes(parsed, &["import_statement", "call_expression"])
        .into_iter()
        .filter_map(|node| {
            let module = candidate_source(parsed, node)?;
            matches_packages(&module, packages).then_some((node, module))
        })
        .collect();
    if candidates.is_empty() {
        return Vec::new();
    }
    let called = called_references(parsed);
    candidates
        .into_iter()
        .flat_map(|(node, module)| {
            let line = line_of(node);
            modules_for(parsed, node, module, &called)
                .into_iter()
                .map(move |target| (target, line))
        })
        .collect()
}

#[cfg(test)]
mod tests;
