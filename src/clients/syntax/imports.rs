use rustc_hash::FxHashMap;
use tree_sitter::Node;

use crate::syntax::ParsedFile;
use crate::syntax::python_calls::import_binding;

use super::{IMPORT_KINDS, field_children, node_text, typed_nodes};

pub fn import_bindings(parsed: &ParsedFile) -> FxHashMap<String, String> {
    let mut bindings = FxHashMap::default();
    for node in typed_nodes(parsed, IMPORT_KINDS) {
        if node.kind() == "import_statement" {
            bind_names(parsed, &mut bindings, node, "");
            continue;
        }
        let module = node
            .child_by_field_name("module_name")
            .filter(|module| module.kind() == "dotted_name");
        if let Some(module) = module {
            let prefix = format!("{}.", node_text(parsed, module));
            bind_names(parsed, &mut bindings, node, &prefix);
        }
    }
    bindings
}

fn bind_names(parsed: &ParsedFile, bindings: &mut FxHashMap<String, String>, statement: Node<'_>, prefix: &str) {
    for name in field_children(statement, "name") {
        let (local, target) = import_binding(&parsed.text, name, prefix);
        bindings.insert(local, target);
    }
}

pub fn imported_name(parsed: &ParsedFile, name: Node<'_>) -> String {
    name.child_by_field_name("name")
        .map(|node| node_text(parsed, node))
        .unwrap_or_else(|| node_text(parsed, name))
        .to_string()
}

pub fn bound_name(parsed: &ParsedFile, name: Node<'_>) -> String {
    name.child_by_field_name("alias")
        .map(|alias| node_text(parsed, alias).to_string())
        .unwrap_or_else(|| imported_name(parsed, name))
}

pub fn qualified(module: &str, name: &str) -> String {
    if name.is_empty() {
        module.to_string()
    } else {
        format!("{module}.{name}")
    }
}

pub fn imported_locals(parsed: &ParsedFile, statement: Node<'_>) -> Vec<String> {
    field_children(statement, "name")
        .into_iter()
        .map(|name| bound_name(parsed, name))
        .collect()
}
