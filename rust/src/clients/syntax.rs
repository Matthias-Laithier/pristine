//! Local syntax helpers shared by the client detectors. These mirror the
//! Python `syntax` helpers while keeping the clients module independent from
//! concurrently evolving syntax internals.

use std::sync::LazyLock;

use regex::Regex;
use rustc_hash::FxHashMap;
use tree_sitter::Node;

use crate::syntax::ParsedFile;

pub const FUNCTION_KIND: &str = "function_definition";
pub const CLASS_KIND: &str = "class_definition";
pub const DECORATED_KIND: &str = "decorated_definition";
pub const SPLATS: &[&str] = &["list_splat_pattern", "dictionary_splat_pattern"];
pub const IMPORT_KINDS: &[&str] = &["import_statement", "import_from_statement"];

static DOTTED_CALLEE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z_][\w.]*(?:\(\)\.\w+)?$").expect("dotted callee regex is valid"));

#[inline]
pub fn node_text<'a>(parsed: &'a ParsedFile, node: Node<'_>) -> &'a str {
    parsed.node_text(node)
}

pub fn compact_text(parsed: &ParsedFile, node: Option<Node<'_>>) -> String {
    let Some(node) = node else {
        return String::new();
    };
    let text = node_text(parsed, node);
    if text.contains([' ', '\n', '\t', '\r']) {
        text.split_whitespace().collect()
    } else {
        text.to_string()
    }
}

pub fn typed_nodes<'t>(parsed: &'t ParsedFile, kinds: &[&str]) -> Vec<Node<'t>> {
    parsed.nodes_of(kinds)
}

pub fn all_nodes<'t>(parsed: &'t ParsedFile) -> Vec<Node<'t>> {
    parsed.all_named_nodes()
}

pub fn named_children(node: Node<'_>) -> Vec<Node<'_>> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor).collect()
}

pub fn field_children<'t>(node: Node<'t>, field: &str) -> Vec<Node<'t>> {
    let mut cursor = node.walk();
    node.children_by_field_name(field, &mut cursor).collect()
}

pub fn ancestors(node: Node<'_>) -> Vec<Node<'_>> {
    let mut out = Vec::new();
    let mut current = node.parent();
    while let Some(parent) = current {
        out.push(parent);
        current = parent.parent();
    }
    out
}

pub fn enclosing_functions(node: Node<'_>) -> Vec<Node<'_>> {
    ancestors(node)
        .into_iter()
        .filter(|ancestor| ancestor.kind() == FUNCTION_KIND)
        .collect()
}

pub fn is_method(function: Node<'_>) -> bool {
    let parent = function.parent();
    let definition = match parent {
        Some(parent) if parent.kind() == DECORATED_KIND => parent,
        _ => function,
    };
    let Some(body) = definition.parent() else {
        return false;
    };
    body.parent().is_some_and(|owner| owner.kind() == CLASS_KIND)
}

fn first_identifier(group: Node<'_>) -> Option<Node<'_>> {
    if group.kind() == "identifier" {
        return Some(group);
    }
    let mut cursor = group.walk();
    if group.named_child_count() > 0 {
        if let Some(first) = group.named_children(&mut cursor).next() {
            if first.kind() == "identifier" {
                return Some(first);
            }
        }
    }
    let mut pending = vec![group];
    while let Some(node) = pending.pop() {
        if node.kind() == "identifier" {
            return Some(node);
        }
        let mut children = named_children(node);
        children.reverse();
        pending.extend(children);
    }
    None
}

pub fn is_variadic(parameter: Node<'_>) -> bool {
    SPLATS.contains(&parameter.kind())
        || named_children(parameter)
            .iter()
            .any(|child| SPLATS.contains(&child.kind()))
}

/// `parameters` variant that reads names through the parsed file.
pub fn parameters_in<'t>(parsed: &ParsedFile, function: Node<'t>) -> FxHashMap<String, Node<'t>> {
    let declared = if function.kind() == FUNCTION_KIND {
        function.child_by_field_name("parameters")
    } else {
        None
    };
    let mut out = FxHashMap::default();
    let Some(declared) = declared else {
        return out;
    };
    let mut cursor = declared.walk();
    for group in declared.named_children(&mut cursor) {
        if let Some(name) = first_identifier(group) {
            out.insert(node_text(parsed, name).to_string(), group);
        }
    }
    out
}

pub fn receiver_name(parsed: &ParsedFile, function: Node<'_>) -> Option<String> {
    if function.kind() != FUNCTION_KIND || !is_method(function) {
        return None;
    }
    let declared = function.child_by_field_name("parameters")?;
    let mut cursor = declared.walk();
    for group in declared.named_children(&mut cursor) {
        if !is_variadic(group) {
            if let Some(name) = first_identifier(group) {
                return Some(node_text(parsed, name).to_string());
            }
        }
    }
    None
}

pub fn own_nodes<'t>(parsed: &'t ParsedFile, scope: Node<'t>, boundaries: &[&str]) -> Vec<Node<'t>> {
    let mut out = Vec::new();
    let mut pending: Vec<Node<'t>> = named_children(scope);
    pending.reverse();
    while let Some(node) = pending.pop() {
        out.push(node);
        if boundaries.contains(&node.kind()) {
            continue;
        }
        let mut children = named_children(node);
        children.reverse();
        pending.extend(children);
    }
    let _ = parsed;
    out
}

fn add_import_names(parsed: &ParsedFile, bindings: &mut FxHashMap<String, String>, names: Vec<Node<'_>>, prefix: &str) {
    for name in names {
        if name.kind() == "aliased_import" {
            let alias = name
                .child_by_field_name("alias")
                .map(|alias| node_text(parsed, alias).to_string());
            let imported = name
                .child_by_field_name("name")
                .map(|node| node_text(parsed, node).to_string())
                .or_else(|| Some(node_text(parsed, name).to_string()))
                .unwrap_or_default();
            let local = alias.clone().unwrap_or_else(|| {
                if prefix.is_empty() {
                    imported.split('.').next().unwrap_or("").to_string()
                } else {
                    imported.clone()
                }
            });
            let value = if prefix.is_empty() && alias.is_none() {
                local.clone()
            } else {
                format!("{prefix}{imported}")
            };
            bindings.insert(local, value);
            continue;
        }
        let imported = node_text(parsed, name).to_string();
        if !prefix.is_empty() {
            bindings.insert(imported.clone(), format!("{prefix}{imported}"));
            continue;
        }
        let local = imported.split('.').next().unwrap_or("").to_string();
        bindings.insert(local.clone(), local);
    }
}

/// Python import bindings: local name to qualified module/name path.
pub fn import_bindings(parsed: &ParsedFile) -> FxHashMap<String, String> {
    let mut bindings = FxHashMap::default();
    for node in typed_nodes(parsed, IMPORT_KINDS) {
        if node.kind() == "import_statement" {
            add_import_names(parsed, &mut bindings, field_children(node, "name"), "");
            continue;
        }
        if let Some(module) = node.child_by_field_name("module_name") {
            if module.kind() == "dotted_name" {
                let prefix = format!("{}.", node_text(parsed, module));
                add_import_names(parsed, &mut bindings, field_children(node, "name"), &prefix);
            }
        }
    }
    bindings
}

fn is_python_identifier(text: &str) -> bool {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) if first == '_' || first.is_alphabetic() => {}
        _ => return false,
    }
    chars.all(|ch| ch == '_' || ch.is_alphanumeric())
}

pub fn qualified_callee(callee: &str, bindings: &FxHashMap<String, String>) -> Option<String> {
    let (head, dot, rest) = match callee.split_once('.') {
        Some((head, rest)) => (head, ".", rest),
        None => (callee, "", ""),
    };
    let base = bindings.get(head)?;
    if dot.is_empty() && head.is_ascii() && is_python_identifier(head) {
        return Some(base.clone());
    }
    if !DOTTED_CALLEE.is_match(callee) {
        return None;
    }
    Some(format!("{base}{dot}{rest}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::syntax::Language;

    fn parse(name: &str, text: &str) -> ParsedFile {
        ParsedFile::parse(name.to_string(), Language::Python, text.to_string(), false).expect("parse")
    }

    #[test]
    fn import_bindings_cover_aliases_and_from_imports() {
        let parsed = parse(
            "a.py",
            "import os.path as path\nimport pkg.mod\nfrom pkg.sub import thing as renamed\n",
        );
        let bindings = import_bindings(&parsed);
        assert_eq!(bindings.get("path").map(String::as_str), Some("os.path"));
        assert_eq!(bindings.get("pkg").map(String::as_str), Some("pkg"));
        assert_eq!(bindings.get("renamed").map(String::as_str), Some("pkg.sub.thing"));
    }

    #[test]
    fn qualified_callee_resolves_heads_and_dotted_forms() {
        let mut bindings = FxHashMap::default();
        bindings.insert("httpx".to_string(), "httpx".to_string());
        bindings.insert("client".to_string(), "httpx.Client".to_string());
        assert_eq!(
            qualified_callee("httpx.AsyncClient", &bindings).as_deref(),
            Some("httpx.AsyncClient")
        );
        assert_eq!(qualified_callee("client", &bindings).as_deref(), Some("httpx.Client"));
        assert_eq!(
            qualified_callee("client.get", &bindings).as_deref(),
            Some("httpx.Client.get")
        );
        assert_eq!(qualified_callee("unknown.thing", &bindings), None);
    }

    #[test]
    fn receiver_and_parameters_handle_methods() {
        let parsed = parse(
            "a.py",
            "class A:\n    def run(self, value: int, *args) -> None:\n        pass\n",
        );
        let function = parsed
            .nodes_of(&["function_definition"])
            .into_iter()
            .next()
            .expect("function");
        assert!(is_method(function));
        assert_eq!(receiver_name(&parsed, function).as_deref(), Some("self"));
        assert!(parameters_in(&parsed, function).contains_key("value"));
        let groups = parsed.nodes_of(&["typed_parameter"]);
        assert!(!is_variadic(groups[0]));
    }

    #[test]
    fn own_nodes_stops_at_boundaries() {
        let parsed = parse("a.py", "def outer():\n    def inner():\n        pass\n    call()\n");
        let outer = parsed.nodes_of(&["function_definition"])[0];
        let inner = parsed.nodes_of(&["function_definition"])[1];
        let nodes = own_nodes(&parsed, outer, &[FUNCTION_KIND]);
        assert!(nodes.iter().any(|node| node.id() == inner.id()));
        assert!(
            !nodes
                .iter()
                .any(|node| node.kind() == "call" && node.parent().is_some_and(|parent| parent.id() == inner.id()))
        );
    }
}
