use std::collections::{HashMap, HashSet};
use std::num::NonZeroU16;

use tree_sitter::{Node, TreeCursor};

use super::collect_import_nodes;
use crate::syntax::fields::{child_by_field_id, field_ids};
use crate::syntax::{Language, ParsedFile, node_text};

struct ImportFields {
    name: Option<NonZeroU16>,
    alias: Option<NonZeroU16>,
    module_name: Option<NonZeroU16>,
    import_statement_kind: u16,
    dotted_name_kind: u16,
}

impl ImportFields {
    fn for_node(node: Node<'_>) -> Self {
        let language = node.language();
        let ids = field_ids(Language::Python);
        Self {
            name: ids.name,
            alias: ids.alias,
            module_name: ids.module_name,
            import_statement_kind: language.id_for_node_kind("import_statement", true),
            dotted_name_kind: language.id_for_node_kind("dotted_name", true),
        }
    }
}

fn field_text<'a>(text: &'a str, node: Node<'_>, field: Option<NonZeroU16>) -> Option<&'a str> {
    field
        .and_then(|id| node.child_by_field_id(id.get()))
        .map(|found| node_text(text, found))
}

fn import_binding_with_fields(text: &str, name: Node<'_>, prefix: &str, fields: &ImportFields) -> (String, String) {
    let alias = field_text(text, name, fields.alias);
    let imported = field_text(text, name, fields.name).unwrap_or_else(|| node_text(text, name));
    let local = alias.unwrap_or_else(|| {
        if prefix.is_empty() {
            imported.split('.').next().unwrap_or("")
        } else {
            imported
        }
    });
    let resolved = if !prefix.is_empty() || alias.is_some() {
        imported
    } else {
        local
    };
    let mut full = String::with_capacity(prefix.len() + resolved.len());
    full.push_str(prefix);
    full.push_str(resolved);
    (local.to_string(), full)
}

fn add_import_children<'a>(
    bindings: &mut HashMap<String, String>,
    text: &str,
    node: Node<'a>,
    prefix: &str,
    fields: &ImportFields,
    cursor: &mut TreeCursor<'a>,
) {
    let Some(name_field) = fields.name else {
        return;
    };
    cursor.reset(node);
    for child in node.children_by_field_id(name_field, cursor) {
        let (local, resolved) = import_binding_with_fields(text, child, prefix, fields);
        bindings.insert(local, resolved);
    }
}

fn add_from_import<'a>(
    bindings: &mut HashMap<String, String>,
    text: &str,
    node: Node<'a>,
    fields: &ImportFields,
    prefix: &mut String,
    cursor: &mut TreeCursor<'a>,
) {
    let Some(module) = fields.module_name.and_then(|id| node.child_by_field_id(id.get())) else {
        return;
    };
    if module.kind_id() != fields.dotted_name_kind {
        return;
    }
    prefix.clear();
    prefix.push_str(node_text(text, module));
    prefix.push('.');
    add_import_children(bindings, text, node, prefix, fields, cursor);
}

fn compute_import_bindings(text: &str, imports: Vec<Node<'_>>) -> HashMap<String, String> {
    let Some(&first) = imports.first() else {
        return HashMap::new();
    };
    let fields = ImportFields::for_node(first);
    let mut cursor = first.walk();
    let mut bindings = HashMap::with_capacity(imports.len());
    let mut prefix = String::new();
    for node in imports {
        if node.kind_id() == fields.import_statement_kind {
            add_import_children(&mut bindings, text, node, "", &fields, &mut cursor);
        } else {
            add_from_import(&mut bindings, text, node, &fields, &mut prefix, &mut cursor);
        }
    }
    bindings
}

pub fn import_bindings_ref(source: &ParsedFile) -> &HashMap<String, String> {
    source.import_bindings.get_or_init(|| {
        if !source.text.contains("import") {
            return HashMap::new();
        }
        let nodes = if source.csr.get().is_some() {
            source.nodes_of(super::IMPORT_KINDS)
        } else {
            collect_import_nodes(&source.text, source.root())
        };
        compute_import_bindings(&source.text, nodes)
    })
}

pub fn import_bindings(source: &ParsedFile) -> HashMap<String, String> {
    import_bindings_ref(source).clone()
}

pub fn import_bindings_in<'a>(text: &str, source: Node<'a>) -> HashMap<String, String> {
    compute_import_bindings(text, collect_import_nodes(text, source))
}

pub fn import_binding(text: &str, name: Node<'_>, prefix: &str) -> (String, String) {
    let fields = ImportFields::for_node(name);
    import_binding_with_fields(text, name, prefix, &fields)
}

fn local_name_with_fields(text: &str, child: Node<'_>, name_field: NonZeroU16, fields: &ImportFields) -> String {
    let bound = fields
        .alias
        .and_then(|id| child.child_by_field_id(id.get()))
        .or_else(|| child.child_by_field_id(name_field.get()))
        .unwrap_or(child);
    node_text(text, bound).split('.').next().unwrap_or("").to_string()
}

fn compute_imported_names(text: &str, imports: Vec<Node<'_>>) -> HashSet<String> {
    let Some(&first) = imports.first() else {
        return HashSet::new();
    };
    let fields = ImportFields::for_node(first);
    let Some(name_field) = fields.name else {
        return HashSet::new();
    };
    let mut cursor = first.walk();
    let mut names = HashSet::with_capacity(imports.len());
    for node in imports {
        cursor.reset(node);
        for child in node.children_by_field_id(name_field, &mut cursor) {
            names.insert(local_name_with_fields(text, child, name_field, &fields));
        }
    }
    names
}

pub fn imported_names_ref(source: &ParsedFile) -> &HashSet<String> {
    source.imported_names.get_or_init(|| {
        if !source.text.contains("import") {
            return HashSet::new();
        }
        let nodes = if source.csr.get().is_some() {
            source.nodes_of(super::IMPORT_KINDS)
        } else {
            collect_import_nodes(&source.text, source.root())
        };
        compute_imported_names(&source.text, nodes)
    })
}

pub fn imported_names(source: &ParsedFile) -> HashSet<String> {
    imported_names_ref(source).clone()
}

pub fn imported_names_in(text: &str, source: Node<'_>) -> HashSet<String> {
    compute_imported_names(text, collect_import_nodes(text, source))
}

pub fn local_name(text: &str, name: Node<'_>) -> String {
    let ids = field_ids(Language::Python);
    let bound = child_by_field_id(name, ids.alias)
        .or_else(|| child_by_field_id(name, ids.name))
        .unwrap_or(name);
    node_text(text, bound).split('.').next().unwrap_or("").to_string()
}
