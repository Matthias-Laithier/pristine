use super::{DEFAULT, NAMESPACE};
use crate::clients::literals::string_content;
use crate::clients::script_imports::{binding_targets, import_bindings, is_type_only_import};
use crate::syntax::{ParsedFile, named_children, node_text};
use rustc_hash::FxHashMap;
use tree_sitter::Node;

const CHILD_PROCESS_MODULES: &[&str] = &["child_process", "node:child_process"];
const PROMISIFIERS: &[&str] = &["promisify", "util.promisify"];
const NUMBER_CONVERSIONS: &[&str] = &["Number", "parseInt", "parseFloat"];
const DEFAULT_OBJECT_PACKAGES: &[&str] = &["dompurify", "isomorphic-dompurify", "lodash", "he"];
const ESCAPING_EXPORTS: &[(&str, &str)] = &[
    ("dompurify", "sanitize"),
    ("isomorphic-dompurify", "sanitize"),
    ("sanitize-html", DEFAULT),
    ("escape-html", DEFAULT),
    ("lodash", "escape"),
    ("lodash-es", "escape"),
    ("lodash/escape", DEFAULT),
    ("he", "escape"),
    ("he", "encode"),
];
pub(super) type Imports = FxHashMap<String, (String, String)>;

fn binding_member(source: &str, target: &str, namespace: bool) -> String {
    if namespace {
        return NAMESPACE.to_string();
    }
    target.get(source.len() + 1..).unwrap_or("").to_string()
}

fn absorb_bindings(parsed: &ParsedFile, statement: Node<'_>, source: &str, imports: &mut Imports) {
    for binding in import_bindings(statement) {
        let namespace = binding.kind() == "namespace_import";
        for (local, target) in binding_targets(parsed, binding, source, true) {
            let member = binding_member(source, &target, namespace);
            imports.insert(local, (source.to_string(), member));
        }
    }
}

fn statement_imports(parsed: &ParsedFile, imports: &mut Imports) {
    for node in parsed.nodes_of(&["import_statement"]) {
        let Some(source) = string_content(parsed, node.child_by_field_name("source")) else {
            continue;
        };
        if !is_type_only_import(node) {
            absorb_bindings(parsed, node, &source, imports);
        }
    }
}

fn require_target<'a>(parsed: &ParsedFile, declarator: Node<'a>) -> Option<(String, Node<'a>)> {
    let value = declarator.child_by_field_name("value")?;
    let function = value.child_by_field_name("function")?;
    if value.kind() != "call_expression" || node_text(&parsed.text, function) != "require" {
        return None;
    }
    let first = named_children(value.child_by_field_name("arguments")?)
        .into_iter()
        .next()?;
    Some((
        string_content(parsed, Some(first))?,
        declarator.child_by_field_name("name")?,
    ))
}

fn absorb_pattern(parsed: &ParsedFile, pattern: Node<'_>, source: &str, imports: &mut Imports) {
    for child in named_children(pattern) {
        let local = child.child_by_field_name("value").unwrap_or(child);
        let key = child.child_by_field_name("key").unwrap_or(child);
        let target = (source.to_string(), parsed.node_text(key).to_string());
        imports.insert(parsed.node_text(local).to_string(), target);
    }
}

fn require_bindings(parsed: &ParsedFile, imports: &mut Imports) {
    if !parsed.text.contains("require") {
        return;
    }
    for declarator in parsed.nodes_of(&["variable_declarator"]) {
        let Some((source, pattern)) = require_target(parsed, declarator) else {
            continue;
        };
        if pattern.kind() == "identifier" {
            imports.insert(
                parsed.node_text(pattern).to_string(),
                (source.clone(), DEFAULT.to_string()),
            );
        }
        if pattern.kind() == "object_pattern" {
            absorb_pattern(parsed, pattern, &source, imports);
        }
    }
}

pub(super) fn script_import_map(parsed: &ParsedFile) -> Imports {
    let mut imports = Imports::default();
    statement_imports(parsed, &mut imports);
    require_bindings(parsed, &mut imports);
    imports
}

fn promisified_binding(parsed: &ParsedFile, declarator: Node<'_>, bindings: &mut FxHashMap<String, String>) {
    let Some(value) = declarator.child_by_field_name("value") else {
        return;
    };
    let callee = parsed.text_of(value.child_by_field_name("function")).unwrap_or("");
    if value.kind() != "call_expression" || !PROMISIFIERS.contains(&callee) {
        return;
    }
    let Some(arguments) = value.child_by_field_name("arguments") else {
        return;
    };
    let Some(first) = named_children(arguments).into_iter().next() else {
        return;
    };
    let name = declarator.child_by_field_name("name");
    let (Some(target), Some(name)) = (bindings.get(parsed.node_text(first)).cloned(), name) else {
        return;
    };
    bindings.insert(parsed.node_text(name).to_string(), target);
}

pub(super) fn child_process_bindings(parsed: &ParsedFile) -> FxHashMap<String, String> {
    let mut bindings: FxHashMap<String, String> = script_import_map(parsed)
        .into_iter()
        .filter(|(_, (source, _))| CHILD_PROCESS_MODULES.contains(&source.as_str()))
        .map(|(local, (_, member))| {
            let target: &str = if member == DEFAULT || member == NAMESPACE {
                NAMESPACE
            } else {
                member.as_str()
            };
            (local, target.to_string())
        })
        .collect();
    if bindings.is_empty() || !parsed.text.contains("promisify") {
        return bindings;
    }
    for node in parsed.nodes_of(&["variable_declarator"]) {
        promisified_binding(parsed, node, &mut bindings);
    }
    bindings
}

pub(super) fn is_escaping_api(parsed: &ParsedFile, call: Node<'_>) -> bool {
    let Some(function) = call.child_by_field_name("function") else {
        return false;
    };
    if NUMBER_CONVERSIONS.contains(&parsed.text_of(Some(function)).unwrap_or("")) {
        return true;
    }
    let property = parsed.text_of(function.child_by_field_name("property")).unwrap_or("");
    if function.kind() == "member_expression" && !["sanitize", "escape", "encode", DEFAULT].contains(&property) {
        return false;
    }
    let imports = script_import_map(parsed);
    if function.kind() == "identifier" {
        let name = parsed.text_of(Some(function)).unwrap_or("");
        return imports
            .get(name)
            .is_some_and(|(source, member)| ESCAPING_EXPORTS.contains(&(source.as_str(), member.as_str())));
    }
    let object = parsed.text_of(function.child_by_field_name("object")).unwrap_or("");
    let Some((source, imported)) = imports.get(object) else {
        return false;
    };
    let is_object =
        imported == NAMESPACE || (imported == DEFAULT && DEFAULT_OBJECT_PACKAGES.contains(&source.as_str()));
    is_object && ESCAPING_EXPORTS.contains(&(source.as_str(), property))
}
