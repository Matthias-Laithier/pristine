use memchr::memmem;
use tree_sitter::Node;

use super::declarations::{attribute_mentions_test, macro_arguments, path_attribute};
use crate::reports::outcomes::RustImport;
use crate::syntax::node_text;

const SKIPPED_MACROS: &[&str] = &[
    "include",
    "include_str",
    "include_bytes",
    "format",
    "println",
    "vec",
    "quote",
    "quote_spanned",
];

#[derive(Default)]
struct ScanState {
    path: Option<String>,
    tested: bool,
}

impl ScanState {
    fn reset(&mut self) {
        *self = Self::default();
    }
}

pub(super) fn record_macro_mods(node: Node<'_>, text: &str, in_test: bool, out: &mut Vec<RustImport>) {
    let Some(mac) = node.child_by_field_name("macro") else {
        return;
    };
    if skipped_macro(node_text(text, mac)) {
        return;
    }
    let Some(arguments) = macro_arguments(node) else {
        return;
    };
    let raw = node_text(text, arguments).as_bytes();
    if memmem::find(raw, b"mod").is_none() || memchr::memchr(b';', raw).is_none() {
        return;
    }
    if !has_token(arguments, "mod") || !has_token(arguments, ";") {
        return;
    }
    scan_tree(arguments, text, in_test, out);
}

fn skipped_macro(name: &str) -> bool {
    let name = name.rsplit("::").next().unwrap_or(name);
    name.starts_with("assert") || SKIPPED_MACROS.contains(&name)
}

fn has_token(node: Node<'_>, kind: &str) -> bool {
    if node.kind() == kind {
        return true;
    }
    if node.kind() != "token_tree" {
        return false;
    }
    let mut cursor = node.walk();
    node.children(&mut cursor).any(|child| has_token(child, kind))
}

fn is_attribute(children: &[Node<'_>], index: usize, text: &str) -> bool {
    let node = children[index];
    node.kind() == "token_tree"
        && index
            .checked_sub(1)
            .and_then(|previous| children.get(previous))
            .is_some_and(|previous| previous.kind() == "#")
        && node_text(text, node).trim_start().starts_with('[')
}

fn scan_tree(node: Node<'_>, text: &str, in_test: bool, out: &mut Vec<RustImport>) {
    let mut cursor = node.walk();
    let children: Vec<Node<'_>> = node.children(&mut cursor).collect();
    let mut state = ScanState::default();
    let mut index = 0;
    while index < children.len() {
        index = scan_child(&children, index, text, in_test, out, &mut state);
    }
}

fn record_attribute(node: Node<'_>, text: &str, state: &mut ScanState) {
    state.tested |= attribute_mentions_test(node_text(text, node));
    if let Some(path) = path_attribute(node, text) {
        state.path = Some(path);
    }
}

fn scan_child(
    children: &[Node<'_>],
    index: usize,
    text: &str,
    in_test: bool,
    out: &mut Vec<RustImport>,
    state: &mut ScanState,
) -> usize {
    let node = children[index];
    if is_attribute(children, index, text) {
        record_attribute(node, text, state);
        return index + 1;
    }
    if node.kind() == "mod" {
        return scan_mod(children, index, text, in_test, out, state);
    }
    if node.kind() == "token_tree" && !skipped_nested_macro(children, index, text) {
        scan_tree(node, text, in_test, out);
    }
    index + 1
}

fn skipped_nested_macro(children: &[Node<'_>], index: usize, text: &str) -> bool {
    let Some(bang) = index.checked_sub(1).and_then(|previous| children.get(previous)) else {
        return false;
    };
    let Some(name) = index.checked_sub(2).and_then(|previous| children.get(previous)) else {
        return false;
    };
    bang.kind() == "!"
        && matches!(name.kind(), "identifier" | "scoped_identifier")
        && skipped_macro(node_text(text, *name))
}

fn inline_body(node: Node<'_>, text: &str) -> bool {
    node.kind() == "token_tree" && node_text(text, node).trim_start().starts_with('{')
}

fn declaration_path(name: Node<'_>, text: &str, state: &mut ScanState) -> String {
    state
        .path
        .take()
        .unwrap_or_else(|| node_text(text, name).trim_start_matches("r#").to_string())
}

fn scan_mod(
    children: &[Node<'_>],
    index: usize,
    text: &str,
    in_test: bool,
    out: &mut Vec<RustImport>,
    state: &mut ScanState,
) -> usize {
    let Some(name) = children.get(index + 1).filter(|node| node.kind() == "identifier") else {
        return index + 1;
    };
    let Some(end) = children.get(index + 2) else {
        return index + 1;
    };
    let declaration = end.kind() == ";";
    if declaration && !state.tested {
        out.push(RustImport {
            line: children[index].start_position().row + 1,
            path: declaration_path(*name, text, state),
            is_mod_decl: true,
            in_test,
        });
    }
    let inline = inline_body(*end, text);
    state.reset();
    if declaration || inline {
        return index + 3;
    }
    index + 1
}
