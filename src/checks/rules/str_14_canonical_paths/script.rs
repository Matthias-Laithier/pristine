use std::collections::HashMap;

use tree_sitter::Node;

use crate::reports::findings::Finding;
use crate::syntax::parsing::compact_str;
use crate::syntax::{ParsedFile, named_children};

use super::shared::{MODULE_BINDING, TRIVIAL_LITERALS, expand_bindings, matching_calls, path_finding};

const SCRIPT_PATH_METHODS: &[&str] = &["join", "resolve"];
const PATH_MODULES: &[&str] = &[
    "path",
    "node:path",
    "path/posix",
    "node:path/posix",
    "path/win32",
    "node:path/win32",
];
const SCRIPT_PATH_ANCHORS: &[&str] = &["__dirname", "__filename", "import.meta.dirname", "import.meta.filename"];

fn script_str(parsed: &ParsedFile, node: Option<Node<'_>>) -> Option<String> {
    let node = node?;
    if !matches!(node.kind(), "string" | "template_string") {
        return None;
    }
    if node.kind() == "template_string"
        && named_children(node)
            .into_iter()
            .any(|child| child.kind() == "template_substitution")
    {
        return None;
    }
    let text = parsed.node_text(node);
    (text.len() >= 2).then(|| text[1..text.len() - 1].to_string())
}

fn named_import_bindings(clause: Node<'_>, parsed: &ParsedFile) -> Vec<(String, String)> {
    let mut bindings = Vec::new();
    for specifier in named_children(clause) {
        let name = specifier
            .child_by_field_name("name")
            .map(|node| parsed.node_text(node))
            .unwrap_or("");
        let local = specifier
            .child_by_field_name("alias")
            .map(|node| parsed.node_text(node))
            .unwrap_or(name);
        bindings.push((local.to_string(), name.to_string()));
    }
    bindings
}

fn clause_child_bindings(child: Node<'_>, parsed: &ParsedFile) -> Vec<(String, String)> {
    if matches!(child.kind(), "identifier" | "namespace_import") {
        let local = named_children(child).first().copied().unwrap_or(child);
        return vec![(parsed.node_text(local).to_string(), MODULE_BINDING.to_string())];
    }
    if child.kind() == "named_imports" {
        return named_import_bindings(child, parsed);
    }
    Vec::new()
}

fn clause_bindings(clause: Node<'_>, parsed: &ParsedFile) -> Vec<(String, String)> {
    named_children(clause)
        .into_iter()
        .flat_map(|child| clause_child_bindings(child, parsed))
        .collect()
}

fn import_bindings(node: Node<'_>, parsed: &ParsedFile) -> Vec<(String, String)> {
    let clause = named_children(node)
        .into_iter()
        .find(|child| child.kind() == "import_clause");
    if let Some(clause) = clause
        && script_str(parsed, node.child_by_field_name("source"))
            .is_some_and(|source| PATH_MODULES.contains(&source.as_str()))
    {
        return clause_bindings(clause, parsed);
    }
    Vec::new()
}

fn require_arguments<'tree>(node: Node<'tree>, parsed: &ParsedFile) -> Option<Vec<Node<'tree>>> {
    let value = node.child_by_field_name("value")?;
    if value.kind() != "call_expression"
        || value
            .child_by_field_name("function")
            .map(|function| parsed.node_text(function))
            != Some("require")
    {
        return None;
    }
    let args = named_children(value.child_by_field_name("arguments")?);
    if args.is_empty()
        || !script_str(parsed, args.first().copied()).is_some_and(|source| PATH_MODULES.contains(&source.as_str()))
    {
        return None;
    }
    Some(args)
}

fn object_bindings(target: Node<'_>, parsed: &ParsedFile) -> Vec<(String, String)> {
    let mut bindings = Vec::new();
    for item in named_children(target) {
        let key = item
            .child_by_field_name("key")
            .map(|node| parsed.node_text(node))
            .unwrap_or_else(|| parsed.node_text(item));
        let value = item
            .child_by_field_name("value")
            .map(|node| parsed.node_text(node))
            .unwrap_or_else(|| parsed.node_text(item));
        bindings.push((value.to_string(), key.to_string()));
    }
    bindings
}

fn require_bindings(node: Node<'_>, parsed: &ParsedFile) -> Vec<(String, String)> {
    if require_arguments(node, parsed).is_none() {
        return Vec::new();
    }
    let target = node.child_by_field_name("name").unwrap_or(node);
    let mut bindings = Vec::new();
    if target.kind() == "identifier" {
        bindings.push((parsed.node_text(target).to_string(), MODULE_BINDING.to_string()));
    }
    if target.kind() == "object_pattern" {
        bindings.extend(object_bindings(target, parsed));
    }
    bindings
}

fn script_targets(parsed: &ParsedFile) -> rustc_hash::FxHashSet<String> {
    let kinds: &[&str] = match (parsed.text.contains("import"), parsed.text.contains("require")) {
        (true, true) => &["import_statement", "variable_declarator"],
        (true, false) => &["import_statement"],
        (false, true) => &["variable_declarator"],
        (false, false) => return rustc_hash::FxHashSet::default(),
    };
    let bindings: HashMap<String, String> = parsed
        .nodes_of(kinds)
        .into_iter()
        .flat_map(|node| {
            if node.kind() == "import_statement" {
                import_bindings(node, parsed)
            } else {
                require_bindings(node, parsed)
            }
        })
        .collect();
    expand_bindings(&bindings, SCRIPT_PATH_METHODS, &[MODULE_BINDING, "posix", "win32"])
}

fn hardcoded_script_arg(argument: Node<'_>, parsed: &ParsedFile) -> bool {
    script_str(parsed, Some(argument)).is_some_and(|value| !TRIVIAL_LITERALS.contains(&value.as_str()))
        || SCRIPT_PATH_ANCHORS.contains(&compact_str(parsed.node_text(argument)).as_ref())
}

pub(super) fn script_findings(parsed: &ParsedFile) -> Vec<Finding> {
    let targets = script_targets(parsed);
    if targets.is_empty() {
        return Vec::new();
    }
    matching_calls(parsed, parsed.nodes_of(&["call_expression"]), &targets)
        .into_iter()
        .filter(|(_, _, arguments)| arguments.iter().any(|argument| hardcoded_script_arg(*argument, parsed)))
        .map(|(node, callee, _)| path_finding(parsed, node, &callee))
        .collect()
}
