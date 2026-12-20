use std::sync::LazyLock;

use aho_corasick::AhoCorasick;
use tree_sitter::Node;

use super::rust_calls::{named_call, qualified, work_for_call};
use super::rust_macro;
use super::scan::{Hit, render};
use super::{attribute_nodes, excluded_scope, module_items};
use crate::reports::findings::Finding;
use crate::syntax::{Language, ParsedFile, line_of};

const INIT_HINTS: &[&str] = &["LazyLock", "lazy_static", "ctor"];
const WORK_HINTS: &[&str] = &["connect", "bind", "open", "reqwest", "Client", "Command"];
static INIT_AC: LazyLock<Option<AhoCorasick>> = LazyLock::new(|| AhoCorasick::new(INIT_HINTS).ok());
static WORK_AC: LazyLock<Option<AhoCorasick>> = LazyLock::new(|| AhoCorasick::new(WORK_HINTS).ok());

pub(super) fn check(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.language != Language::Rust || parsed.is_test || !prefilter(parsed) {
        return Vec::new();
    }
    let items = module_items(parsed.root());
    let mut hits = call_hits(parsed, &items);
    hits.extend(rust_macro::hits(parsed, &items));
    render(parsed, hits)
}

fn prefilter(parsed: &ParsedFile) -> bool {
    let bytes = parsed.bytes();
    INIT_AC.as_ref().is_some_and(|ac| ac.is_match(bytes)) && WORK_AC.as_ref().is_some_and(|ac| ac.is_match(bytes))
}

fn call_hits(parsed: &ParsedFile, items: &[Node<'_>]) -> Vec<Hit> {
    let mut hits = Vec::new();
    if parsed.text.contains("LazyLock") {
        collect_lazy_hits(parsed, items, &mut hits);
    }
    if parsed.text.contains("ctor") && parsed.text.contains("#[") {
        collect_ctor_hits(parsed, items, &mut hits);
    }
    hits
}

fn collect_lazy_hits(parsed: &ParsedFile, items: &[Node<'_>], hits: &mut Vec<Hit>) {
    for &item in items {
        if item.kind() != "static_item" {
            continue;
        }
        let Some(value) = lazy_static_value(parsed, item) else {
            continue;
        };
        if excluded_scope(parsed, item) {
            continue;
        }
        walk_lazy_value(parsed, value, hits);
    }
}

fn walk_lazy_value(parsed: &ParsedFile, value: Node<'_>, hits: &mut Vec<Hit>) {
    let args_id = value.child_by_field_name("arguments").map(|args| args.id());
    let mut stack = vec![(value, false)];
    while let Some((node, in_closure)) = stack.pop() {
        if node.kind() == "call_expression"
            && let Some(work) = work_for_call(parsed, node)
            && !excluded_scope(parsed, node)
        {
            hits.push((node.start_byte(), line_of(node), work));
        }
        push_lazy_children(node, in_closure, args_id, &mut stack);
    }
}

fn push_lazy_children<'tree>(
    node: Node<'tree>,
    in_closure: bool,
    args_id: Option<usize>,
    stack: &mut Vec<(Node<'tree>, bool)>,
) {
    let is_lazy_args = Some(node.id()) == args_id;
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        match child.kind() {
            "function_item" | "macro_invocation" | "macro_invocation_item" | "async_block" => {}
            "closure_expression" if !in_closure && is_lazy_args => stack.push((child, true)),
            "closure_expression" => {}
            _ => stack.push((child, in_closure)),
        }
    }
}

fn collect_ctor_hits(parsed: &ParsedFile, items: &[Node<'_>], hits: &mut Vec<Hit>) {
    for &function in items {
        if function.kind() != "function_item" || !is_ctor(parsed, function) || excluded_scope(parsed, function) {
            continue;
        }
        walk_ctor_function(parsed, function, hits);
    }
}

fn push_ctor_children<'tree>(node: Node<'tree>, stack: &mut Vec<Node<'tree>>) {
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        if !matches!(child.kind(), "function_item" | "closure_expression" | "async_block") {
            stack.push(child);
        }
    }
}

fn walk_ctor_function(parsed: &ParsedFile, function: Node<'_>, hits: &mut Vec<Hit>) {
    let mut stack = Vec::new();
    push_ctor_children(function, &mut stack);
    while let Some(node) = stack.pop() {
        if node.kind() == "call_expression"
            && let Some(work) = work_for_call(parsed, node)
            && !excluded_scope(parsed, node)
        {
            hits.push((node.start_byte(), line_of(node), work));
        }
        push_ctor_children(node, &mut stack);
    }
}

fn lazy_static_value<'tree>(parsed: &ParsedFile, item: Node<'tree>) -> Option<Node<'tree>> {
    let kind = item.child_by_field_name("type")?;
    let value = item.child_by_field_name("value")?;
    (lazy_lock_type(parsed, kind) && named_call(parsed, value, "LazyLock::new")).then_some(value)
}

fn lazy_lock_type(parsed: &ParsedFile, node: Node<'_>) -> bool {
    let raw = parsed.node_text(node);
    if !raw.contains("LazyLock") {
        return false;
    }
    let text = parsed.compact_text(Some(node));
    let base = text.split('<').next().unwrap_or("").trim_start_matches("::");
    qualified(base, "LazyLock")
}

fn is_ctor(parsed: &ParsedFile, function: Node<'_>) -> bool {
    attribute_nodes(function).into_iter().any(|attribute| {
        matches!(
            parsed.compact_text(Some(attribute)).as_ref(),
            "#[ctor::ctor]" | "#[::ctor::ctor]"
        )
    })
}
