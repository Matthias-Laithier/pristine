use tree_sitter::Node;

use super::messages::{DBG, EXPECT, EXPECT_ERR, PANIC, UNREACHABLE, UNWRAP, UNWRAP_ERR};
use crate::syntax::ParsedFile;

const KNOWN_STD_MACROS: &[&str] = &[
    "print",
    "println",
    "eprint",
    "eprintln",
    "format",
    "format_args",
    "write",
    "writeln",
    "vec",
    "matches",
    "assert",
    "assert_eq",
    "assert_ne",
    "debug_assert",
    "debug_assert_eq",
    "debug_assert_ne",
];
const KNOWN_LOG_MACROS: &[&str] = &["trace", "debug", "info", "warn", "error"];

pub(super) fn macro_message(parsed: &ParsedFile, node: Node<'_>) -> Option<&'static str> {
    let path = parsed.compact_text(node.child_by_field_name("macro"));
    if let Some(direct) = direct_macro_message(path.as_ref()) {
        return Some(direct);
    }
    if !is_known_macro_path(path.as_ref()) {
        return None;
    }
    let mut cursor = node.walk();
    let tree = node.children(&mut cursor).find(|child| child.kind() == "token_tree")?;
    scan_macro_tokens(parsed, tree)
}

fn direct_macro_message(path: &str) -> Option<&'static str> {
    let path = path.trim_start_matches("::");
    let std_name = path
        .strip_prefix("std::")
        .or_else(|| path.strip_prefix("core::"))
        .unwrap_or(path);
    match std_name {
        "panic" => Some(PANIC),
        "unreachable" => Some(UNREACHABLE),
        "dbg" => Some(DBG),
        _ => None,
    }
}

fn is_known_macro_path(path: &str) -> bool {
    let path = path.trim_start_matches("::");
    let std_name = path
        .strip_prefix("std::")
        .or_else(|| path.strip_prefix("core::"))
        .or_else(|| path.strip_prefix("alloc::"))
        .unwrap_or(path);
    if KNOWN_STD_MACROS.contains(&std_name) {
        return true;
    }
    let log_name = path
        .strip_prefix("log::")
        .or_else(|| path.strip_prefix("tracing::"))
        .unwrap_or(path);
    KNOWN_LOG_MACROS.contains(&log_name)
}

fn scan_macro_tokens(parsed: &ParsedFile, tree: Node<'_>) -> Option<&'static str> {
    let mut cursor = tree.walk();
    let tokens: Vec<Node<'_>> = tree.children(&mut cursor).collect();
    let mut index = 0;
    while index < tokens.len() {
        let (found, next_index) = inspect_macro_token(parsed, &tokens, index);
        if found.is_some() {
            return found;
        }
        index = next_index;
    }
    None
}

fn inspect_macro_token(parsed: &ParsedFile, tokens: &[Node<'_>], index: usize) -> (Option<&'static str>, usize) {
    if let Some(result) = check_nested_macro(parsed, tokens, index) {
        return result;
    }
    if let Some(found) = check_token_method(parsed, tokens, index) {
        return (Some(found), index + 1);
    }
    let found = (tokens[index].kind() == "token_tree")
        .then(|| scan_macro_tokens(parsed, tokens[index]))
        .flatten();
    (found, index + 1)
}

fn check_nested_macro(parsed: &ParsedFile, tokens: &[Node<'_>], index: usize) -> Option<(Option<&'static str>, usize)> {
    if tokens[index].kind() != "identifier"
        || tokens.get(index + 1).map(Node::kind) != Some("!")
        || tokens.get(index + 2).map(Node::kind) != Some("token_tree")
    {
        return None;
    }
    if index > 0 && tokens[index - 1].kind() == "." {
        return None;
    }
    let path = nested_macro_path(parsed, tokens, index);
    if let Some(direct) = direct_macro_message(&path) {
        return Some((Some(direct), index + 3));
    }
    let nested = is_known_macro_path(&path)
        .then(|| scan_macro_tokens(parsed, tokens[index + 2]))
        .flatten();
    Some((nested, index + 3))
}

fn nested_macro_path(parsed: &ParsedFile, tokens: &[Node<'_>], index: usize) -> String {
    let mut start = index;
    while start >= 2 && tokens[start - 1].kind() == "::" && is_path_segment(tokens[start - 2].kind()) {
        start -= 2;
    }
    let mut path = String::new();
    for token in &tokens[start..=index] {
        path.push_str(parsed.node_text(*token));
    }
    path
}

fn is_path_segment(kind: &str) -> bool {
    matches!(kind, "identifier" | "crate" | "self" | "super")
}

fn check_token_method(parsed: &ParsedFile, tokens: &[Node<'_>], index: usize) -> Option<&'static str> {
    if tokens[index].kind() != "." {
        return None;
    }
    let method = tokens.get(index + 1).filter(|node| node.kind() == "identifier")?;
    let args = tokens.get(index + 2).filter(|node| node.kind() == "token_tree")?;
    match parsed.node_text(*method) {
        "unwrap" if is_empty_parens(parsed, *args) => Some(UNWRAP),
        "unwrap_err" if is_empty_parens(parsed, *args) => Some(UNWRAP_ERR),
        "expect" if is_single_arg_parens(parsed, *args) => Some(EXPECT),
        "expect_err" if is_single_arg_parens(parsed, *args) => Some(EXPECT_ERR),
        _ => None,
    }
}

fn is_empty_parens(parsed: &ParsedFile, tree: Node<'_>) -> bool {
    let text = parsed.node_text(tree);
    if !text.starts_with('(') || !text.ends_with(')') {
        return false;
    }
    let mut cursor = tree.walk();
    tree.children(&mut cursor)
        .filter(|child| !matches!(child.kind(), "(" | ")" | "line_comment" | "block_comment"))
        .count()
        == 0
}

fn is_single_arg_parens(parsed: &ParsedFile, tree: Node<'_>) -> bool {
    let text = parsed.node_text(tree);
    if !text.starts_with('(') || !text.ends_with(')') {
        return false;
    }
    let mut cursor = tree.walk();
    let inner: Vec<Node<'_>> = tree
        .children(&mut cursor)
        .filter(|child| !matches!(child.kind(), "(" | ")" | "line_comment" | "block_comment"))
        .collect();
    if inner.is_empty() {
        return false;
    }
    let last = inner.len() - 1;
    !inner
        .iter()
        .enumerate()
        .any(|(idx, child)| child.kind() == "," && idx != last)
}
