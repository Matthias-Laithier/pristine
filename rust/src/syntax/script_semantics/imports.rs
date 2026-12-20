use rustc_hash::FxHashMap;
use tree_sitter::Node;

use crate::syntax::{ParsedFile, named_children};

fn string_content<'a>(parsed: &'a ParsedFile, node: Option<Node<'_>>) -> Option<&'a str> {
    let node = node.filter(|node| node.kind() == "string")?;
    Some(parsed.node_text(node).trim_matches(|ch| matches!(ch, '"' | '\'' | '`')))
}

fn import_bindings(statement: Node<'_>) -> Vec<Node<'_>> {
    let mut cursor = statement.walk();
    let clause = statement
        .named_children(&mut cursor)
        .find(|child| child.kind() == "import_clause");
    clause.map(named_children).unwrap_or_default()
}

fn merge_named_imports(parsed: &ParsedFile, binding: Node<'_>, module: &str, members: &mut FxHashMap<String, String>) {
    for specifier in named_children(binding) {
        let name = specifier
            .child_by_field_name("name")
            .map(|node| parsed.node_text(node))
            .unwrap_or("");
        let local = specifier
            .child_by_field_name("alias")
            .map(|node| parsed.node_text(node))
            .unwrap_or(name);
        members
            .entry(local.to_string())
            .or_insert_with(|| format!("{module}.{name}"));
    }
}

fn merge_import_binding(parsed: &ParsedFile, binding: Node<'_>, module: &str, members: &mut FxHashMap<String, String>) {
    match binding.kind() {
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
    let module = string_content(parsed, statement.child_by_field_name("source")).unwrap_or("");
    let mut members = FxHashMap::default();
    for binding in import_bindings(statement) {
        merge_import_binding(parsed, binding, module, &mut members);
    }
    members
}
