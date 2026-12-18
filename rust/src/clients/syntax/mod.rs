use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use crate::syntax::ParsedFile;

pub const FUNCTION_KIND: &str = "function_definition";
pub const CLASS_KIND: &str = "class_definition";
pub const DECORATED_KIND: &str = "decorated_definition";
pub const SPLATS: &[&str] = &["list_splat_pattern", "dictionary_splat_pattern"];
pub const IMPORT_KINDS: &[&str] = &["import_statement", "import_from_statement"];
pub const STRING_LITERAL_KINDS: &[&str] = &["string"];

mod callee;
mod imports;

pub use crate::syntax::python_scopes::{ancestors, enclosing_functions, is_method, is_variadic};
pub use callee::qualified_callee;
pub use imports::{bound_name, import_bindings, imported_locals, imported_name, qualified};

#[inline]
pub fn node_text<'a>(parsed: &'a ParsedFile, node: Node<'_>) -> &'a str {
    parsed.node_text(node)
}

pub fn compact_text(parsed: &ParsedFile, node: Option<Node<'_>>) -> String {
    parsed.compact_text(node).into_owned()
}

pub fn string_content(parsed: &ParsedFile, node: Option<Node<'_>>) -> Option<String> {
    let node = node.filter(|node| STRING_LITERAL_KINDS.contains(&node.kind()))?;
    Some(
        parsed
            .node_text(node)
            .trim_matches(|ch| matches!(ch, '"' | '\'' | '`'))
            .to_string(),
    )
}

pub fn typed_nodes<'t>(parsed: &'t ParsedFile, kinds: &[&str]) -> Vec<Node<'t>> {
    parsed.nodes_of(kinds)
}

pub fn all_nodes<'t>(parsed: &'t ParsedFile) -> Vec<Node<'t>> {
    parsed.all_named_nodes()
}

pub fn named_children(node: Node<'_>) -> Vec<Node<'_>> {
    crate::syntax::named_children(node)
}

pub fn field_children<'t>(node: Node<'t>, field: &str) -> Vec<Node<'t>> {
    crate::syntax::children_by_field(node, field)
}

fn reversed_children(node: Node<'_>) -> Vec<Node<'_>> {
    let mut children = named_children(node);
    children.reverse();
    children
}

fn first_identifier(group: Node<'_>) -> Option<Node<'_>> {
    if group.kind() == "identifier" {
        return Some(group);
    }
    if let Some(first) = named_children(group).into_iter().next()
        && first.kind() == "identifier"
    {
        return Some(first);
    }
    let mut pending = vec![group];
    while let Some(node) = pending.pop() {
        if node.kind() == "identifier" {
            return Some(node);
        }
        pending.extend(reversed_children(node));
    }
    None
}

pub fn parameters_in<'t>(parsed: &ParsedFile, function: Node<'t>) -> FxHashMap<String, Node<'t>> {
    let parameters = function
        .child_by_field_name("parameters")
        .filter(|_| function.kind() == FUNCTION_KIND);
    let Some(declared) = parameters else {
        return FxHashMap::default();
    };
    named_children(declared)
        .into_iter()
        .filter_map(|group| first_identifier(group).map(|name| (node_text(parsed, name).to_string(), group)))
        .collect()
}

pub fn receiver_name(parsed: &ParsedFile, function: Node<'_>) -> Option<String> {
    crate::syntax::python_scopes::receiver_name(&parsed.text, function).map(str::to_string)
}

pub fn own_nodes<'t>(_parsed: &ParsedFile, scope: Node<'t>, boundaries: &[&str]) -> Vec<Node<'t>> {
    crate::syntax::python_scopes::own_nodes(scope, boundaries, None)
}

pub fn dotted_prefixes(text: &str) -> FxHashSet<String> {
    let mut prefix = String::new();
    text.split('.')
        .map(|part| {
            if !prefix.is_empty() {
                prefix.push('.');
            }
            prefix.push_str(part);
            prefix.clone()
        })
        .collect()
}

#[cfg(test)]
mod tests;
