//! SAFE-38 Python non-constant-time secret comparisons and non-crypto randomness.

use std::collections::HashMap;

use tree_sitter::Node;

use super::patterns::{error_finding, is_comparison_secret_name, is_random_secret_context, is_rotation_compare_name};
use crate::reports::findings::Finding;
use crate::syntax::calls::callee_of;
use crate::syntax::python_calls::qualified_callee;
use crate::syntax::python_strings::is_constant_string;
use crate::syntax::{ParsedFile, named_children};

const EQ_OPS: &[&str] = &["==", "!="];
const TRIVIAL_LITERAL_KINDS: &[&str] = &["none", "true", "false", "integer", "float"];
const PYTHON_RANDOM_CALLS: &[&str] = &[
    "random.choice",
    "random.choices",
    "random.randint",
    "random.randrange",
    "random.randbytes",
    "random.getrandbits",
    "random.random",
];
const COMPARE_FIX: &str = "use hmac.compare_digest() for constant-time secret comparison";
const RANDOM_FIX: &str = "use the secrets module instead of random for security-sensitive values";

fn leaf_name(parsed: &ParsedFile, node: Node<'_>) -> String {
    if node.kind() == "identifier" {
        return parsed.node_text(node).to_string();
    }
    if node.kind() == "attribute" {
        return parsed
            .text_of(node.child_by_field_name("attribute"))
            .unwrap_or("")
            .to_string();
    }
    String::new()
}

fn secret_operand_name(parsed: &ParsedFile, node: Node<'_>) -> Option<String> {
    let leaf = leaf_name(parsed, node);
    if leaf.is_empty() || !is_comparison_secret_name(&leaf) {
        return None;
    }
    if node.kind() == "attribute" {
        Some(parsed.node_text(node).to_string())
    } else {
        Some(leaf)
    }
}

fn is_trivial_py_operand(parsed: &ParsedFile, node: Node<'_>) -> bool {
    if TRIVIAL_LITERAL_KINDS.contains(&node.kind()) {
        return true;
    }
    is_constant_string(node) && parsed.node_text(node).trim_matches(['"', '\'']).is_empty()
}

fn has_eq_op(node: Node<'_>) -> bool {
    (0..node.child_count()).any(|index| {
        node.child(index)
            .is_some_and(|child| !child.is_named() && EQ_OPS.contains(&child.kind()))
    })
}

fn py_comparison_findings(parsed: &ParsedFile, findings: &mut Vec<Finding>) {
    for node in parsed.nodes_of(&["comparison_operator"]) {
        let named = named_children(node);
        if named.len() < 2 || !has_eq_op(node) {
            continue;
        }
        let left = named[0];
        let right = *named.last().expect("two operands");
        if is_trivial_py_operand(parsed, left) || is_trivial_py_operand(parsed, right) {
            continue;
        }
        if is_rotation_compare_name(&leaf_name(parsed, left)) || is_rotation_compare_name(&leaf_name(parsed, right)) {
            continue;
        }
        if let Some(secret) = secret_operand_name(parsed, left).or_else(|| secret_operand_name(parsed, right)) {
            findings.push(error_finding(
                parsed,
                node,
                format!("non-constant-time comparison on '{secret}'; {COMPARE_FIX}"),
            ));
        }
    }
}

fn random_target_context(parsed: &ParsedFile, call: Node<'_>) -> Option<String> {
    let mut parent = call.parent();
    while let Some(current) = parent {
        if current.kind() == "function_definition" {
            let name = parsed.function_name(current).to_string();
            return is_random_secret_context(&name).then_some(name);
        }
        if current.kind() == "assignment" {
            let target = parsed
                .text_of(current.child_by_field_name("left"))
                .unwrap_or("")
                .rsplit('.')
                .next()
                .unwrap_or("");
            if !target.is_empty() && is_random_secret_context(target) {
                return Some(target.to_string());
            }
        }
        parent = current.parent();
    }
    None
}

fn py_random_findings(parsed: &ParsedFile, bindings: &HashMap<String, String>, findings: &mut Vec<Finding>) {
    for call in parsed.nodes_of(&["call"]) {
        let callee = callee_of(&parsed.text, call);
        let qualified = qualified_callee(&callee, bindings).unwrap_or_else(|| callee.to_string());
        if !PYTHON_RANDOM_CALLS.contains(&qualified.as_str()) {
            continue;
        }
        if let Some(context) = random_target_context(parsed, call) {
            findings.push(error_finding(
                parsed,
                call,
                format!("uses non-cryptographic '{qualified}()' for '{context}'; {RANDOM_FIX}"),
            ));
        }
    }
}

pub fn scan_python_crypto(parsed: &ParsedFile, bindings: &HashMap<String, String>, findings: &mut Vec<Finding>) {
    py_comparison_findings(parsed, findings);
    if parsed.text.contains("random") || bindings.values().any(|value| value.starts_with("random.")) {
        py_random_findings(parsed, bindings, findings);
    }
}
