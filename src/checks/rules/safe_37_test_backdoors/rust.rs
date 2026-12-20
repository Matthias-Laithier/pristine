use tree_sitter::Node;

use super::{RUST_TEST_ENV_KEYS, error, mentions_any};
use crate::checks::boundaries::data_flow::common::push_line;
use crate::reports::findings::Finding;
use crate::syntax::ParsedFile;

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

fn matches_compact_name(raw: &str, expected: &str) -> bool {
    if !raw.contains(expected) {
        return false;
    }
    let trimmed = raw.trim_start_matches("::");
    if trimmed == expected {
        return true;
    }
    let compact: String = raw.split_whitespace().collect();
    compact.trim_start_matches("::") == expected
}

fn is_env_call_name(raw: &str) -> bool {
    if !raw.contains("var") {
        return false;
    }
    let trimmed = raw.trim_start_matches("::");
    if ENV_CALLS.contains(&trimmed) {
        return true;
    }
    if !raw.bytes().any(|byte| byte.is_ascii_whitespace()) {
        return false;
    }
    let compact: String = raw.split_whitespace().collect();
    ENV_CALLS.contains(&compact.trim_start_matches("::"))
}

fn env_call_key<'a>(parsed: &'a ParsedFile, call: Node<'_>) -> Option<&'a str> {
    let function = call.child_by_field_name("function")?;
    if !is_env_call_name(parsed.node_text(function)) {
        return None;
    }
    let argument = call.child_by_field_name("arguments")?.named_child(0)?;
    let key = string_value(parsed, argument)?;
    RUST_TEST_ENV_KEYS.contains(&key).then_some(key)
}

fn macro_argument(node: Node<'_>) -> Option<Node<'_>> {
    let mut arguments = None;
    for index in 0..node.named_child_count() {
        if let Some(child) = node.named_child(index as u32)
            && child.kind() == "token_tree"
        {
            arguments = Some(child);
            break;
        }
    }
    let arguments = arguments?;
    (arguments.named_child_count() == 1)
        .then(|| arguments.named_child(0))
        .flatten()
}

fn option_env_key<'a>(parsed: &'a ParsedFile, node: Node<'_>) -> Option<&'a str> {
    let macro_node = node.child_by_field_name("macro")?;
    if !matches_compact_name(parsed.node_text(macro_node), "option_env") {
        return None;
    }
    let key = string_value(parsed, macro_argument(node)?)?;
    RUST_TEST_ENV_KEYS.contains(&key).then_some(key)
}

fn is_cfg_test(parsed: &ParsedFile, node: Node<'_>) -> bool {
    let Some(macro_node) = node.child_by_field_name("macro") else {
        return false;
    };
    if !matches_compact_name(parsed.node_text(macro_node), "cfg") {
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

fn macro_finding(parsed: &ParsedFile, node: Node<'_>, check_option_env: bool, check_cfg: bool) -> Option<Finding> {
    if check_option_env && let Some(key) = option_env_key(parsed, node) {
        if parsed.rust_semantics().in_test_scope(parsed, node) {
            return None;
        }
        let detail = format!("reads test env var '{key}'");
        return Some(error(parsed, node, &detail));
    }
    if check_cfg
        && is_cfg_test(parsed, node)
        && !parsed.rust_semantics().in_test_scope(parsed, node)
        && in_function_body(node)
    {
        return Some(error(parsed, node, "branches on cfg!(test) test mode"));
    }
    None
}

fn scan_env_calls(parsed: &ParsedFile, findings: &mut Vec<Finding>, reported: &mut Vec<usize>) {
    for node in parsed.nodes_of(&["call_expression"]) {
        let Some(key) = env_call_key(parsed, node) else {
            continue;
        };
        if parsed.rust_semantics().in_test_scope(parsed, node) {
            continue;
        }
        let detail = format!("reads test env var '{key}'");
        push_line(findings, reported, error(parsed, node, &detail));
    }
}

pub(super) fn scan(parsed: &ParsedFile, findings: &mut Vec<Finding>) {
    let mut reported = Vec::new();
    let has_env_key = mentions_any(&parsed.text, RUST_TEST_ENV_KEYS);
    if has_env_key && parsed.text.contains("var") {
        scan_env_calls(parsed, findings, &mut reported);
    }
    let check_option_env = has_env_key && parsed.text.contains("option_env");
    let check_cfg = parsed.text.contains("cfg") && parsed.text.contains("test") && parsed.text.contains('!');
    if !check_option_env && !check_cfg {
        return;
    }
    for node in parsed.nodes_of(&["macro_invocation"]) {
        if let Some(finding) = macro_finding(parsed, node, check_option_env, check_cfg) {
            push_line(findings, &mut reported, finding);
        }
    }
}
