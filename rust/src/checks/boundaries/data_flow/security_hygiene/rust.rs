use super::context::context_field;
use super::error_finding;
use super::secret_names::is_random_secret_context;
use super::secret_names::is_secret_env_key;
use crate::reports::findings::Finding;
use crate::syntax::parsing::compact_text;
use crate::syntax::{ParsedFile, named_children};
use tree_sitter::Node;

const FALLBACK_FIX: &str = "require the secret from the environment or secret manager without a hardcoded fallback";
const WEAK_HASH_FIX: &str = "use argon2/bcrypt/scrypt or SHA-256+ for password and auth material";
const WEAK_HASH_ROOTS: &[&str] = &["md5", "sha1"];
const SECRET_HINTS: &[&str] = &[
    "password", "passwd", "secret", "token", "nonce", "otp", "csrf", "salt", "auth", "api_key", "apikey", "jwt",
];
const TEST_ATTRIBUTES: &[&str] = &[
    "#[cfg(test)]",
    "#![cfg(test)]",
    "#[cfg(all(test))]",
    "#![cfg(all(test))]",
];
const SKIPPED_SIBLINGS: &[&str] = &["line_comment", "block_comment", "attribute_item"];
fn string_value<'a>(parsed: &'a ParsedFile, node: Node<'_>) -> Option<&'a str> {
    if !matches!(node.kind(), "string_literal" | "raw_string_literal") {
        return None;
    }
    let raw = parsed.node_text(node);
    let quote = raw.find('"')?;
    let hashes = raw.as_bytes()[..quote].iter().filter(|byte| **byte == b'#').count();
    raw.get(quote + 1..raw.len().checked_sub(1 + hashes)?)
        .filter(|value| !value.is_empty())
}
fn env_var_key<'a>(parsed: &'a ParsedFile, node: Node<'_>) -> Option<&'a str> {
    if node.kind() != "call_expression" {
        return None;
    }
    let callee = compact_text(&parsed.text, node.child_by_field_name("function"));
    let callee = callee.as_ref();
    if !(callee == "env::var" || callee.ends_with("::env::var")) {
        return None;
    }
    string_value(parsed, node.child_by_field_name("arguments")?.named_child(0)?)
}
fn has_literal_default(parsed: &ParsedFile, node: Node<'_>) -> bool {
    match node.kind() {
        "string_literal" | "raw_string_literal" => string_value(parsed, node).is_some(),
        "closure_expression" => node
            .child_by_field_name("body")
            .is_some_and(|body| has_literal_default(parsed, body)),
        "call_expression" => {
            let literal_argument = node
                .child_by_field_name("arguments")
                .and_then(|arguments| arguments.named_child(0))
                .is_some_and(|argument| has_literal_default(parsed, argument));
            let literal_receiver = node
                .child_by_field_name("function")
                .and_then(|function| function.child_by_field_name("value"))
                .is_some_and(|value| has_literal_default(parsed, value));
            literal_argument || literal_receiver
        }
        _ => false,
    }
}
fn env_fallback_key<'a>(parsed: &'a ParsedFile, call: Node<'_>) -> Option<&'a str> {
    let function = call
        .child_by_field_name("function")
        .filter(|function| function.kind() == "field_expression")?;
    if !matches!(
        parsed.text_of(function.child_by_field_name("field")),
        Some("unwrap_or" | "unwrap_or_else")
    ) {
        return None;
    }
    let key = env_var_key(parsed, function.child_by_field_name("value")?)?;
    if !is_secret_env_key(key) {
        return None;
    }
    let fallback = call.child_by_field_name("arguments")?.named_child(0)?;
    has_literal_default(parsed, fallback).then_some(key)
}
fn weak_hash_algorithm(callee: &str) -> Option<&'static str> {
    let root = callee.split("::").next()?;
    WEAK_HASH_ROOTS.iter().copied().find(|candidate| *candidate == root)
}
fn argument_context<'a>(parsed: &'a ParsedFile, call: Node<'_>) -> Option<&'a str> {
    let arguments = call.child_by_field_name("arguments")?;
    named_children(arguments)
        .into_iter()
        .map(|argument| parsed.node_text(argument))
        .find(|name| is_random_secret_context(name))
}
fn ancestor_context<'a>(parsed: &'a ParsedFile, ancestor: Node<'_>) -> Option<&'a str> {
    let field = context_field(ancestor)?;
    parsed
        .text_of(ancestor.child_by_field_name(field))
        .filter(|name| is_random_secret_context(name))
}
fn secret_context<'a>(parsed: &'a ParsedFile, call: Node<'_>) -> Option<&'a str> {
    if let Some(name) = argument_context(parsed, call) {
        return Some(name);
    }
    crate::syntax::python_scopes::ancestors(call)
        .into_iter()
        .find_map(|ancestor| ancestor_context(parsed, ancestor))
}
fn record_env_fallback(parsed: &ParsedFile, call: Node<'_>, key: &str, findings: &mut Vec<Finding>) {
    if in_cfg_test(parsed, call) {
        return;
    }
    let message = format!("hardcoded fallback default for secret '{key}'; {FALLBACK_FIX}");
    findings.push(error_finding(parsed, call, message));
}
fn weak_hash_call_finding(parsed: &ParsedFile, call: Node<'_>) -> Option<Finding> {
    let function = call.child_by_field_name("function")?;
    let callee = compact_text(&parsed.text, Some(function));
    let algorithm = weak_hash_algorithm(callee.as_ref())?;
    let context = secret_context(parsed, call).filter(|_| !in_cfg_test(parsed, call))?;
    Some(error_finding(
        parsed,
        call,
        format!("uses weak hash '{algorithm}()' in security-sensitive context '{context}'; {WEAK_HASH_FIX}"),
    ))
}
pub(super) fn scan_rust(parsed: &ParsedFile, findings: &mut Vec<Finding>) {
    let text = &parsed.text;
    let env = text.contains("env");
    let weak = (text.contains("md5") || text.contains("sha1")) && SECRET_HINTS.iter().any(|hint| text.contains(hint));
    if !env && !weak {
        return;
    }
    for call in parsed.nodes_of(&["call_expression"]) {
        if env && let Some(key) = env_fallback_key(parsed, call) {
            record_env_fallback(parsed, call, key, findings);
            continue;
        }
        if !weak {
            continue;
        }
        if let Some(finding) = weak_hash_call_finding(parsed, call) {
            findings.push(finding);
        }
    }
}

fn is_cfg_test_attribute(text: &str) -> bool {
    let compact: String = text.chars().filter(|character| !character.is_whitespace()).collect();
    TEST_ATTRIBUTES.contains(&compact.as_str())
        || compact.starts_with("#[cfg(all(test,")
        || compact.starts_with("#![cfg(all(test,")
}
fn has_inner_cfg_test(parsed: &ParsedFile, container: Node<'_>) -> bool {
    for index in 0..container.named_child_count() as u32 {
        let Some(child) = container.named_child(index) else {
            return false;
        };
        if child.kind() == "inner_attribute_item" && is_cfg_test_attribute(parsed.node_text(child)) {
            return true;
        }
    }
    false
}
fn preceding_test_attribute(parsed: &ParsedFile, container: Node<'_>) -> bool {
    let mut sibling = container.prev_sibling();
    while let Some(previous) = sibling {
        if previous.kind() == "attribute_item" && is_cfg_test_attribute(parsed.node_text(previous)) {
            return true;
        }
        if !SKIPPED_SIBLINGS.contains(&previous.kind()) {
            return false;
        }
        sibling = previous.prev_sibling();
    }
    false
}
pub(super) fn in_cfg_test(parsed: &ParsedFile, node: Node<'_>) -> bool {
    if !parsed.text.contains("cfg") {
        return false;
    }
    for container in std::iter::successors(Some(node), |current| current.parent()) {
        let is_root = matches!(container.kind(), "source_file" | "declaration_list");
        if is_root && has_inner_cfg_test(parsed, container) {
            return true;
        }
        if preceding_test_attribute(parsed, container) {
            return true;
        }
    }
    false
}
