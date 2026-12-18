use tree_sitter::Node;

use super::{RUST_TEST_ENV_KEYS, error};
use crate::checks::boundaries::data_flow::common::push_line;
use crate::checks::boundaries::execution_b::rust_safety::is_in_rust_test_scope;
use crate::reports::findings::Finding;
use crate::syntax::{ParsedFile, named_children};

const ENV_CALLS: &[&str] = &["std::env::var", "std::env::var_os", "env::var", "env::var_os"];

fn string_value<'a>(parsed: &'a ParsedFile, node: Node<'_>) -> Option<&'a str> {
    if !matches!(node.kind(), "string_literal" | "raw_string_literal") {
        return None;
    }
    let raw = parsed.node_text(node);
    let quote = raw.find('"')?;
    let hashes = raw.as_bytes()[..quote].iter().filter(|byte| **byte == b'#').count();
    raw.get(quote + 1..raw.len().checked_sub(1 + hashes)?)
}

fn in_tests_module(parsed: &ParsedFile, node: Node<'_>) -> bool {
    let mut current = Some(node);
    while let Some(item) = current {
        if item.kind() == "mod_item" && parsed.text_of(item.child_by_field_name("name")) == Some("tests") {
            return true;
        }
        current = item.parent();
    }
    false
}

fn in_test_scope(parsed: &ParsedFile, node: Node<'_>) -> bool {
    is_in_rust_test_scope(parsed, node) || in_tests_module(parsed, node)
}

fn env_call_key<'a>(parsed: &'a ParsedFile, call: Node<'_>) -> Option<&'a str> {
    let callee = parsed.compact_text(call.child_by_field_name("function"));
    if !ENV_CALLS.contains(&callee.trim_start_matches("::")) {
        return None;
    }
    let argument = call.child_by_field_name("arguments")?.named_child(0)?;
    let key = string_value(parsed, argument)?;
    RUST_TEST_ENV_KEYS.contains(&key).then_some(key)
}

fn macro_argument(node: Node<'_>) -> Option<Node<'_>> {
    let arguments = named_children(node)
        .into_iter()
        .find(|child| child.kind() == "token_tree")?;
    let mut values = named_children(arguments).into_iter();
    let first = values.next()?;
    values.next().is_none().then_some(first)
}

fn option_env_key<'a>(parsed: &'a ParsedFile, node: Node<'_>) -> Option<&'a str> {
    let name = parsed.compact_text(node.child_by_field_name("macro"));
    if name.trim_start_matches("::") != "option_env" {
        return None;
    }
    let key = string_value(parsed, macro_argument(node)?)?;
    RUST_TEST_ENV_KEYS.contains(&key).then_some(key)
}

fn is_cfg_test(parsed: &ParsedFile, node: Node<'_>) -> bool {
    let name = parsed.compact_text(node.child_by_field_name("macro"));
    if name.trim_start_matches("::") != "cfg" {
        return false;
    }
    macro_argument(node).is_some_and(|argument| argument.kind() == "identifier" && parsed.node_text(argument) == "test")
}

fn in_function_body(node: Node<'_>) -> bool {
    let mut current = node;
    while let Some(parent) = current.parent() {
        if matches!(parent.kind(), "function_item" | "closure_expression")
            && parent.child_by_field_name("body") == Some(current)
        {
            return true;
        }
        current = parent;
    }
    false
}

fn macro_finding(parsed: &ParsedFile, node: Node<'_>) -> Option<Finding> {
    if in_test_scope(parsed, node) {
        return None;
    }
    if let Some(key) = option_env_key(parsed, node) {
        let detail = format!("reads test env var '{key}'");
        return Some(error(parsed, node, &detail));
    }
    (is_cfg_test(parsed, node) && in_function_body(node))
        .then(|| error(parsed, node, "branches on cfg!(test) test mode"))
}

pub(super) fn scan(parsed: &ParsedFile, findings: &mut Vec<Finding>) {
    let mut reported = Vec::new();
    for node in parsed.nodes_of(&["call_expression"]) {
        if in_test_scope(parsed, node) {
            continue;
        }
        let Some(key) = env_call_key(parsed, node) else {
            continue;
        };
        let detail = format!("reads test env var '{key}'");
        push_line(findings, &mut reported, error(parsed, node, &detail));
    }
    for node in parsed.nodes_of(&["macro_invocation"]) {
        if let Some(finding) = macro_finding(parsed, node) {
            push_line(findings, &mut reported, finding);
        }
    }
}
