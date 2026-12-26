use rustc_hash::FxHashMap;
use tree_sitter::Node;

use crate::syntax::fields::{child_by_field_id, field_ids};
use crate::syntax::{ParsedFile, named_children};

fn string_content<'a>(parsed: &'a ParsedFile, node: Option<Node<'_>>) -> Option<&'a str> {
    let node = node.filter(|node| parsed.kind_of(*node) == "string")?;
    Some(parsed.node_text(node).trim_matches(|ch| matches!(ch, '"' | '\'' | '`')))
}

fn import_bindings<'a>(parsed: &ParsedFile, statement: Node<'a>) -> Vec<Node<'a>> {
    let mut cursor = statement.walk();
    if !cursor.goto_first_child() {
        return Vec::new();
    }
    loop {
        let child = cursor.node();
        if child.is_named() && parsed.kind_of(child) == "import_clause" {
            return named_children(child);
        }
        if !cursor.goto_next_sibling() {
            return Vec::new();
        }
    }
}

fn merge_named_imports(parsed: &ParsedFile, binding: Node<'_>, module: &str, members: &mut FxHashMap<String, String>) {
    let fields = field_ids(parsed.language);
    for specifier in named_children(binding) {
        let name = child_by_field_id(specifier, fields.name)
            .map(|node| parsed.node_text(node))
            .unwrap_or("");
        let local = child_by_field_id(specifier, fields.alias)
            .map(|node| parsed.node_text(node))
            .unwrap_or(name);
        members
            .entry(local.to_string())
            .or_insert_with(|| format!("{module}.{name}"));
    }
}

fn merge_import_binding(parsed: &ParsedFile, binding: Node<'_>, module: &str, members: &mut FxHashMap<String, String>) {
    match parsed.kind_of(binding) {
        "named_imports" => merge_named_imports(parsed, binding, module, members),
        "namespace_import" => {
            let local = named_children(binding)
                .into_iter()
                .next()
                .map(|node| parsed.node_text(node))
                .unwrap_or("");
            members.entry(local.to_string()).or_insert_with(|| module.to_string());
        }
        _ => {
            let local = parsed.node_text(binding);
            members.entry(local.to_string()).or_insert_with(|| module.to_string());
        }
    }
}

pub fn script_imported_names(parsed: &ParsedFile, statement: Node<'_>) -> FxHashMap<String, String> {
    let source = child_by_field_id(statement, field_ids(parsed.language).source);
    let module = string_content(parsed, source).unwrap_or("");
    let mut members = FxHashMap::default();
    for binding in import_bindings(parsed, statement) {
        merge_import_binding(parsed, binding, module, &mut members);
    }
    members
}
