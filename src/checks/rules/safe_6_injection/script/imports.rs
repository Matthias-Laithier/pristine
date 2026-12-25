use super::{DEFAULT, NAMESPACE};
use crate::clients::literals::string_content;
use crate::clients::script_imports::{binding_targets, import_bindings, is_type_only_import};
use crate::syntax::fields::{child_by_field_id, field_ids};
use crate::syntax::{ParsedFile, named_children, node_text};
use rustc_hash::FxHashMap;
use tree_sitter::Node;

const CHILD_PROCESS_MODULES: &[&str] = &["child_process", "node:child_process"];
const PROMISIFIERS: &[&str] = &["promisify", "util.promisify"];
pub(super) type Imports = FxHashMap<String, (String, String)>;

fn first_named_child(node: Node<'_>) -> Option<Node<'_>> {
    let mut cursor = node.walk();
    if !cursor.goto_first_child() {
        return None;
    }
    loop {
        if cursor.node().is_named() {
            return Some(cursor.node());
        }
        if !cursor.goto_next_sibling() {
            return None;
        }
    }
}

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
    let source_field = field_ids(parsed.language).source;
    for node in parsed.nodes_of(&["import_statement"]) {
        let Some(source) = string_content(parsed, child_by_field_id(node, source_field)) else {
            continue;
        };
        if !is_type_only_import(node) {
            absorb_bindings(parsed, node, &source, imports);
        }
    }
}

fn require_target<'a>(parsed: &ParsedFile, declarator: Node<'a>) -> Option<(String, Node<'a>)> {
    let fields = field_ids(parsed.language);
    let value = child_by_field_id(declarator, fields.value)?;
    let function = child_by_field_id(value, fields.function)?;
    if value.kind() != "call_expression" || node_text(&parsed.text, function) != "require" {
        return None;
    }
    let first = first_named_child(child_by_field_id(value, fields.arguments)?)?;
    Some((
        string_content(parsed, Some(first))?,
        child_by_field_id(declarator, fields.name)?,
    ))
}

fn absorb_pattern(parsed: &ParsedFile, pattern: Node<'_>, source: &str, imports: &mut Imports) {
    let fields = field_ids(parsed.language);
    for child in named_children(pattern) {
        let local = child_by_field_id(child, fields.value).unwrap_or(child);
        let key = child_by_field_id(child, fields.key).unwrap_or(child);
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
    let fields = field_ids(parsed.language);
    let Some(value) = child_by_field_id(declarator, fields.value) else {
        return;
    };
    let callee = parsed.text_of(child_by_field_id(value, fields.function)).unwrap_or("");
    if value.kind() != "call_expression" || !PROMISIFIERS.contains(&callee) {
        return;
    }
    let Some(first) = child_by_field_id(value, fields.arguments).and_then(first_named_child) else {
        return;
    };
    let name = child_by_field_id(declarator, fields.name);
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
