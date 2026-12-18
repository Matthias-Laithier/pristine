use tree_sitter::{Node, Tree};

use super::declarations::{preceded_by_path_attribute, previous_attributes, record_include};
use crate::imports::paths::basename;
use crate::reports::outcomes::RustImport;
use crate::syntax::node_text;

const INTERNAL_CRATES: &[&str] = &["crate", "self", "super", "std", "core", "alloc", "proc_macro", "test"];
const RUST_TEST_SUPPORT_FILES: &[&str] = &["tests.rs", "tests_support.rs", "test_support.rs"];
const ITEM_CONTAINERS: &[&str] = &[
    "source_file",
    "declaration_list",
    "block",
    "function_item",
    "impl_item",
    "trait_item",
    "foreign_mod_item",
    "expression_statement",
];

pub fn external_crates_in_imports(imports: &[RustImport]) -> Vec<(usize, String)> {
    let mut crates: Vec<(usize, String)> = imports
        .iter()
        .filter(|import| !import.is_mod_decl)
        .filter_map(|import| {
            let segment = import.path.split("::").next()?;
            (!INTERNAL_CRATES.contains(&segment)).then(|| (import.line, segment.to_string()))
        })
        .collect();
    crates.dedup();
    crates
}

pub fn is_rust_test_support(path: &str) -> bool {
    let name = basename(path);
    RUST_TEST_SUPPORT_FILES.contains(&name) || name.ends_with("_tests.rs")
}

pub fn extract_rust_imports(text: &str, tree: &Tree) -> Vec<RustImport> {
    let mut imports = Vec::new();
    collect_items(tree.root_node(), text, false, &mut imports);
    imports
}

fn collect_items(node: Node<'_>, text: &str, in_test: bool, out: &mut Vec<RustImport>) {
    let mut cursor = node.walk();
    let mut scope_test = in_test;
    for child in node.named_children(&mut cursor) {
        let kind = child.kind();
        if kind == "inner_attribute_item" {
            scope_test |= attribute_mentions_test(node_text(text, child));
            continue;
        }
        let item_test = scope_test || preceded_by_test_attribute(child, text);
        match kind {
            "mod_item" => record_mod(child, text, item_test, out),
            "use_declaration" => record_use(child, text, item_test, out),
            "macro_invocation" => record_include(child, text, item_test, out),
            kind if ITEM_CONTAINERS.contains(&kind) => collect_items(child, text, item_test, out),
            _ => {}
        }
    }
}

fn attribute_mentions_test(attribute: &str) -> bool {
    if attribute
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .collect::<String>()
        .contains("not(test)")
    {
        return false;
    }
    let mut word = String::new();
    let mut quoted = false;
    for ch in attribute.chars() {
        match ch {
            '"' => {
                quoted = !quoted;
                word.clear();
            }
            _ if quoted => {}
            _ if ch.is_alphanumeric() || ch == '_' => word.push(ch),
            _ if std::mem::take(&mut word) == "test" => return true,
            _ => {}
        }
    }
    word == "test"
}

fn preceded_by_test_attribute(node: Node<'_>, text: &str) -> bool {
    previous_attributes(node).any(|previous| attribute_mentions_test(node_text(text, previous)))
}

fn record_mod(node: Node<'_>, text: &str, in_test: bool, out: &mut Vec<RustImport>) {
    let Some(name) = node.child_by_field_name("name") else {
        return;
    };
    let Some(body) = node.child_by_field_name("body") else {
        let path = preceded_by_path_attribute(node, text)
            .unwrap_or_else(|| node_text(text, name).trim_start_matches("r#").to_string());
        out.push(RustImport {
            line: node.start_position().row + 1,
            path,
            is_mod_decl: true,
            in_test,
        });
        return;
    };
    collect_items(body, text, in_test, out);
}

fn record_use(node: Node<'_>, text: &str, in_test: bool, out: &mut Vec<RustImport>) {
    let Some(argument) = node.child_by_field_name("argument") else {
        return;
    };
    let line = node.start_position().row + 1;
    let mut prefix = Vec::new();
    let mut paths = Vec::new();
    flatten_use(argument, text, &mut prefix, &mut paths);
    for path in paths.into_iter().filter(|path| !path.is_empty()) {
        out.push(RustImport {
            line,
            path,
            is_mod_decl: false,
            in_test,
        });
    }
}

fn flatten_children(node: Node<'_>, text: &str, prefix: &mut Vec<String>, out: &mut Vec<String>) {
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        flatten_use(child, text, prefix, out);
    }
}

fn flatten_scoped(node: Node<'_>, text: &str, prefix: &mut Vec<String>, out: &mut Vec<String>) {
    if let Some(path) = node.child_by_field_name("path") {
        push_segments(path, text, prefix);
    }
    if let Some(list) = node.child_by_field_name("list") {
        flatten_use(list, text, prefix, out);
    }
}

fn flatten_aliased(node: Node<'_>, text: &str, prefix: &mut Vec<String>, out: &mut Vec<String>) {
    if let Some(path) = node.child_by_field_name("path") {
        flatten_use(path, text, prefix, out);
    }
}

fn flatten_wildcard(node: Node<'_>, text: &str, prefix: &mut Vec<String>, out: &mut Vec<String>) {
    let mut cursor = node.walk();
    if let Some(path) = node.named_children(&mut cursor).next() {
        push_segments(path, text, prefix);
    }
    out.push(prefix.join("::"));
}

fn flatten_use(node: Node<'_>, text: &str, prefix: &mut Vec<String>, out: &mut Vec<String>) {
    let base = prefix.len();
    match node.kind() {
        "use_list" => flatten_children(node, text, prefix, out),
        "scoped_use_list" => flatten_scoped(node, text, prefix, out),
        "use_as_clause" => flatten_aliased(node, text, prefix, out),
        "use_wildcard" => flatten_wildcard(node, text, prefix, out),
        _ => {
            push_segments(node, text, prefix);
            out.push(prefix.join("::"));
        }
    }
    prefix.truncate(base);
}

fn push_segments(node: Node<'_>, text: &str, segments: &mut Vec<String>) {
    if node.kind() == "scoped_identifier" {
        if let Some(path) = node.child_by_field_name("path") {
            push_segments(path, text, segments);
        }
        if let Some(name) = node.child_by_field_name("name") {
            push_segments(name, text, segments);
        }
        return;
    }
    let segment = node_text(text, node).trim_start_matches("r#");
    if is_path_segment(segment) {
        segments.push(segment.to_string());
    }
}

fn is_path_segment(segment: &str) -> bool {
    segment
        .chars()
        .next()
        .is_some_and(|first| first.is_alphabetic() || first == '_')
        && segment.chars().all(|ch| ch.is_alphanumeric() || ch == '_')
}
