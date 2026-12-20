use std::sync::LazyLock;

use tree_sitter::Node;

use crate::reports::outcomes::RustImport;
use crate::syntax::{Language, is_rust_test_attribute, kind_id_for, node_text};

struct DeclKinds {
    token_tree: u16,
    string_literal: u16,
    raw_string_literal: u16,
    scoped_identifier: u16,
}

fn decl_kinds() -> &'static DeclKinds {
    static KINDS: LazyLock<DeclKinds> = LazyLock::new(|| DeclKinds {
        token_tree: kind_id_for(Language::Rust, "token_tree"),
        string_literal: kind_id_for(Language::Rust, "string_literal"),
        raw_string_literal: kind_id_for(Language::Rust, "raw_string_literal"),
        scoped_identifier: kind_id_for(Language::Rust, "scoped_identifier"),
    });
    &KINDS
}

fn path_literal(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.starts_with('r') {
        return raw_path_literal(raw);
    }
    let inner = raw.strip_prefix('"')?.strip_suffix('"')?;
    Some(unescape_path(inner))
}

fn raw_path_literal(raw: &str) -> Option<String> {
    let rest = raw.strip_prefix('r')?;
    let hashes = rest.bytes().take_while(|byte| *byte == b'#').count();
    let rest = rest.get(hashes..)?.strip_prefix('"')?;
    let terminator = format!("\"{}", "#".repeat(hashes));
    rest.strip_suffix(&terminator).map(str::to_string)
}

fn unescape_path(inner: &str) -> String {
    if !inner.contains('\\') {
        return inner.to_string();
    }
    let mut output = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(character) = chars.next() {
        if character != '\\' {
            output.push(character);
            continue;
        }
        match chars.next() {
            Some('\\') => output.push('\\'),
            Some('"') => output.push('"'),
            Some(other) => {
                output.push('\\');
                output.push(other);
            }
            None => output.push('\\'),
        }
    }
    output
}

fn attribute_inner(attribute: &str) -> Option<&str> {
    let attribute = attribute.trim();
    attribute
        .strip_prefix("#[")
        .or_else(|| attribute.strip_prefix('['))?
        .strip_suffix(']')
}

pub(super) fn path_attribute(node: Node<'_>, text: &str) -> Option<String> {
    let inner = attribute_inner(node_text(text, node))?;
    let (name, value) = inner.split_once('=')?;
    if name.trim() != "path" {
        return None;
    }
    path_literal(value)
}

pub(super) fn record_pending_attribute(
    node: Node<'_>,
    text: &str,
    skip_test: bool,
    want_path: bool,
    pending_test: &mut bool,
    pending_path: &mut Option<String>,
) {
    let raw = node_text(text, node);
    if !skip_test && !*pending_test {
        *pending_test = attribute_mentions_test(raw);
    }
    if want_path
        && raw.contains("path")
        && let Some(path) = path_attribute(node, text)
    {
        *pending_path = Some(path);
    }
}

pub(super) fn attribute_mentions_test(attribute: &str) -> bool {
    let trimmed = attribute.trim();
    if trimmed.starts_with('[') {
        return is_rust_test_attribute(&format!("#{trimmed}"));
    }
    is_rust_test_attribute(trimmed)
}

pub(super) fn macro_arguments(node: Node<'_>) -> Option<Node<'_>> {
    let token_tree = decl_kinds().token_tree;
    let mut cursor = node.walk();
    node.named_children(&mut cursor)
        .find(|child| child.kind_id() == token_tree)
}

fn include_literal(node: Node<'_>) -> Option<Node<'_>> {
    let kinds = decl_kinds();
    let arguments = macro_arguments(node)?;
    let mut cursor = arguments.walk();
    arguments
        .named_children(&mut cursor)
        .find(|child| child.kind_id() == kinds.string_literal || child.kind_id() == kinds.raw_string_literal)
}

pub(super) fn push_segments<'a>(node: Node<'_>, text: &'a str, segments: &mut Vec<&'a str>) {
    if node.kind_id() == decl_kinds().scoped_identifier {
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
        segments.push(segment);
    }
}

fn is_path_segment(segment: &str) -> bool {
    segment
        .chars()
        .next()
        .is_some_and(|first| first.is_alphabetic() || first == '_')
        && segment.chars().all(|ch| ch.is_alphanumeric() || ch == '_')
}

pub(super) fn record_include(node: Node<'_>, text: &str, in_test: bool, out: &mut Vec<RustImport>) {
    let Some(mac) = node.child_by_field_name("macro") else {
        return;
    };
    if node_text(text, mac).rsplit("::").next() != Some("include") {
        return;
    }
    let Some(literal) = include_literal(node) else {
        return;
    };
    let Some(path) = path_literal(node_text(text, literal)) else {
        return;
    };
    out.push(RustImport {
        line: node.start_position().row + 1,
        path,
        is_mod_decl: true,
        in_test,
    });
}
