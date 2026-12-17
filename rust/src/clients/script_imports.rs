//! Script client import target detection.

use rustc_hash::FxHashSet;
use tree_sitter::Node;

use crate::clients::literals::string_content;
use crate::clients::syntax::{compact_text, named_children, node_text, typed_nodes};
use crate::syntax::{ParsedFile, line_of};

pub const SCRIPT_LOADER_NAMES: &[&str] = &["require", "import"];
pub const THROW_KIND: &str = "throw_statement";
pub const DECLARATOR_KIND: &str = "variable_declarator";
pub const BINDING_KINDS: &[&str] = &["identifier", "shorthand_property_identifier_pattern"];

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
        if call.parent().is_some_and(|parent| parent.kind() == THROW_KIND) {
            continue;
        }
        let Some(field) = calling_kind(call) else {
            continue;
        };
        let callee = compact_text(parsed, call.child_by_field_name(field));
        callees.insert(callee.clone());
        let head = callee.split('(').next().unwrap_or("");
        let mut prefix = String::new();
        for part in head.split('.') {
            if prefix.is_empty() {
                prefix = part.to_string();
            } else {
                prefix.push('.');
                prefix.push_str(part);
            }
            receivers.insert(prefix.clone());
        }
    }
    CalledReferences { callees, receivers }
}

pub fn is_type_only_import(statement: Node<'_>) -> bool {
    let mut cursor = statement.walk();
    statement.children(&mut cursor).any(|child| child.kind() == "type")
}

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

fn named_binding_targets(
    parsed: &ParsedFile,
    binding: Node<'_>,
    source: &str,
    runtime_only: bool,
) -> Vec<(String, String)> {
    let mut targets = Vec::new();
    for specifier in named_children(binding) {
        if runtime_only && is_type_only_import(specifier) {
            continue;
        }
        let name = specifier
            .child_by_field_name("name")
            .map(|name| node_text(parsed, name))
            .unwrap_or("");
        let local = specifier
            .child_by_field_name("alias")
            .map(|alias| node_text(parsed, alias))
            .unwrap_or(name);
        targets.push((local.to_string(), format!("{source}/{name}")));
    }
    targets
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

pub fn named_import_targets(
    parsed: &ParsedFile,
    source: &str,
    named_imports: Node<'_>,
    called: &CalledReferences,
) -> Vec<String> {
    let mut targets = Vec::new();
    for specifier in named_children(named_imports) {
        let local = specifier
            .child_by_field_name("alias")
            .or_else(|| specifier.child_by_field_name("name"));
        if !is_type_only_import(specifier)
            && called.calls_export(local.map(|node| node_text(parsed, node)).unwrap_or(""))
        {
            let name = specifier
                .child_by_field_name("name")
                .map(|node| node_text(parsed, node))
                .unwrap_or("");
            targets.push(format!("{source}/{name}"));
        }
    }
    targets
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

pub fn is_used_load(parsed: &ParsedFile, call: Node<'_>, called: &CalledReferences) -> bool {
    let declarator = call.parent();
    let target = declarator
        .filter(|declarator| declarator.kind() == DECLARATOR_KIND)
        .and_then(|declarator| declarator.child_by_field_name("name"));
    let Some(target) = target else {
        return false;
    };
    if target.kind() == "identifier" {
        return called.calls_into_module(node_text(parsed, target));
    }
    let mut pending = vec![target];
    while let Some(node) = pending.pop() {
        if BINDING_KINDS.contains(&node.kind()) && called.calls_export(node_text(parsed, node)) {
            return true;
        }
        pending.extend(named_children(node));
    }
    false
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
    if packages.contains(module) {
        return true;
    }
    module
        .match_indices('/')
        .any(|(index, _)| packages.contains(&module[..index]))
}

fn candidate_source(parsed: &ParsedFile, node: Node<'_>) -> Option<String> {
    if node.kind() == "import_statement" {
        return if is_type_only_import(node) {
            None
        } else {
            string_content(parsed, node.child_by_field_name("source"))
        };
    }
    loader_source(parsed, node)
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
    let mut out = Vec::new();
    for (node, module) in candidates {
        let line = line_of(node);
        if node.kind() == "import_statement" {
            out.extend(
                script_import_targets(parsed, node, &called)
                    .into_iter()
                    .map(|target| (target, line)),
            );
        } else if is_used_load(parsed, node, &called) {
            out.push((module, line));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::syntax::Language;

    fn parse(name: &str, text: &str) -> ParsedFile {
        ParsedFile::parse(name.to_string(), Language::TypeScript, text.to_string(), false).expect("parse")
    }

    fn modules(text: &str) -> Vec<String> {
        script_import_modules(&parse("a.ts", text), None)
            .into_iter()
            .map(|(module, _)| module)
            .collect()
    }

    #[test]
    fn named_and_default_imports_resolve_to_used_exports() {
        assert_eq!(
            modules("import { Client } from 'httpx';\nnew Client();\n"),
            vec!["httpx/Client"]
        );
        assert_eq!(modules("import axios from 'axios';\naxios.get('/x');\n"), vec!["axios"]);
    }

    #[test]
    fn namespace_imports_resolve_to_the_module() {
        assert_eq!(
            modules("import * as undici from 'undici';\nundici.request('/x');\n"),
            vec!["undici"]
        );
    }

    #[test]
    fn unused_and_type_only_imports_are_ignored() {
        assert!(modules("import { Client } from 'httpx';\n").is_empty());
        assert!(modules("import type { Client } from 'httpx';\nnew Client();\n").is_empty());
    }

    #[test]
    fn require_and_import_calls_count_as_loads() {
        assert_eq!(
            modules("const axios = require('axios');\naxios.get('/x');\n"),
            vec!["axios"]
        );
        assert_eq!(
            modules("const { Client } = require('undici');\nnew Client();\n"),
            vec!["undici"]
        );
        assert!(modules("const unused = require('undici');\n").is_empty());
    }

    #[test]
    fn throw_statements_do_not_count_as_usage() {
        assert!(modules("import { Error } from 'httpx';\nthrow new Error('x');\n").is_empty());
    }

    #[test]
    fn package_matching_supports_scoped_packages() {
        let parsed = parse(
            "a.ts",
            "import { S3Client } from '@aws-sdk/client-s3';\nnew S3Client({});\n",
        );
        let packages: FxHashSet<String> = ["@aws-sdk".to_string()].into_iter().collect();
        assert_eq!(
            script_import_modules(&parsed, Some(&packages)),
            vec![("@aws-sdk/client-s3/S3Client".to_string(), 1)]
        );
    }
}
