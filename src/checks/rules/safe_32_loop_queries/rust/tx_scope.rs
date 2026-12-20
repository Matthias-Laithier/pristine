use tree_sitter::Node;

use crate::checks::boundaries::backend::common::ParsedFile;
use crate::checks::boundaries::backend::rust_support::{callee, path_matches};
use crate::syntax::named_children;
use crate::syntax::parsing::subtree_nodes;

const SKIP_ITEMS: &[&str] = &[
    "function_item",
    "mod_item",
    "impl_item",
    "struct_item",
    "enum_item",
    "trait_item",
    "type_item",
    "const_item",
    "static_item",
];

enum StmtOutcome {
    Continue,
    Handled,
    Shadowed,
}

pub(super) fn scan_block<F>(
    parsed: &ParsedFile,
    block: Node<'_>,
    after_byte: usize,
    binding: &str,
    on_call: &mut F,
) -> bool
where
    F: FnMut(Node<'_>) -> bool,
{
    for stmt in named_children(block) {
        if stmt.start_byte() < after_byte {
            continue;
        }
        match scan_statement(parsed, stmt, binding, on_call) {
            StmtOutcome::Handled => return true,
            StmtOutcome::Shadowed => break,
            StmtOutcome::Continue => {}
        }
    }
    false
}

fn scan_statement<F>(parsed: &ParsedFile, stmt: Node<'_>, binding: &str, on_call: &mut F) -> StmtOutcome
where
    F: FnMut(Node<'_>) -> bool,
{
    if stmt.kind() != "let_declaration" {
        return if scan_node(parsed, stmt, binding, on_call) {
            StmtOutcome::Handled
        } else {
            StmtOutcome::Continue
        };
    }
    if stmt
        .child_by_field_name("value")
        .is_some_and(|value| scan_node(parsed, value, binding, on_call))
    {
        return StmtOutcome::Handled;
    }
    if pattern_binds(parsed, stmt.child_by_field_name("pattern"), binding) {
        StmtOutcome::Shadowed
    } else {
        StmtOutcome::Continue
    }
}

fn scan_node<F>(parsed: &ParsedFile, node: Node<'_>, binding: &str, on_call: &mut F) -> bool
where
    F: FnMut(Node<'_>) -> bool,
{
    if SKIP_ITEMS.contains(&node.kind()) {
        return false;
    }
    match node.kind() {
        "block" => return scan_block(parsed, node, 0, binding, on_call),
        "closure_expression" if pattern_binds(parsed, node.child_by_field_name("parameters"), binding) => {
            return false;
        }
        "for_expression" => return scan_for_loop(parsed, node, binding, on_call),
        "match_arm" if pattern_binds(parsed, node.child_by_field_name("pattern"), binding) => return false,
        "call_expression" if on_call(node) => return true,
        "identifier" if parsed.node_text(node) == binding && is_moved_value(parsed, node) => return true,
        _ => {}
    }
    named_children(node)
        .into_iter()
        .any(|child| scan_node(parsed, child, binding, on_call))
}

fn scan_for_loop<F>(parsed: &ParsedFile, node: Node<'_>, binding: &str, on_call: &mut F) -> bool
where
    F: FnMut(Node<'_>) -> bool,
{
    if node
        .child_by_field_name("value")
        .is_some_and(|value| scan_node(parsed, value, binding, on_call))
    {
        return true;
    }
    if pattern_binds(parsed, node.child_by_field_name("pattern"), binding) {
        return false;
    }
    node.child_by_field_name("body")
        .is_some_and(|body| scan_node(parsed, body, binding, on_call))
}

pub(super) fn pattern_binds(parsed: &ParsedFile, pattern: Option<Node<'_>>, name: &str) -> bool {
    pattern.is_some_and(|node| {
        subtree_nodes(node)
            .into_iter()
            .any(|item| item.kind() == "identifier" && parsed.node_text(item) == name)
    })
}

pub(super) fn expr_refs_ident(parsed: &ParsedFile, node: Node<'_>, name: &str) -> bool {
    if SKIP_ITEMS.contains(&node.kind()) {
        return false;
    }
    if node.kind() == "closure_expression" && pattern_binds(parsed, node.child_by_field_name("parameters"), name) {
        return false;
    }
    if node.kind() == "identifier" && parsed.node_text(node) == name {
        return !node.parent().is_some_and(|parent| {
            (parent.kind() == "field_expression" && parent.child_by_field_name("field") == Some(node))
                || parent.kind() == "scoped_identifier"
        });
    }
    named_children(node)
        .into_iter()
        .any(|child| expr_refs_ident(parsed, child, name))
}

fn is_moved_value(parsed: &ParsedFile, ident: Node<'_>) -> bool {
    let mut current = ident;
    while let Some(parent) = current.parent() {
        match parent.kind() {
            "field_expression" | "scoped_identifier" | "reference_expression" | "mut_pattern" => return false,
            "unary_expression" | "parenthesized_expression" => current = parent,
            "let_declaration" if parent.child_by_field_name("pattern") == Some(current) => return false,
            "arguments" if is_drop_call(parsed, parent) => return false,
            _ => return true,
        }
    }
    true
}

fn is_drop_call(parsed: &ParsedFile, arguments: Node<'_>) -> bool {
    let Some(call) = arguments.parent().filter(|node| node.kind() == "call_expression") else {
        return false;
    };
    let name = callee(parsed, call);
    name == "drop" || path_matches(&name, "mem::drop")
}
