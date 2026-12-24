use std::collections::HashMap;

use tree_sitter::Node;

use super::super::{error_finding, is_secret_env_key};
use crate::reports::findings::Finding;
use crate::syntax::calls::callee_of;
use crate::syntax::python_calls::{keyword_values, positional_arguments, qualified_callee};
use crate::syntax::python_strings::is_constant_string;
use crate::syntax::{ParsedFile, named_children};

const ENV_GET_CALLS: &[&str] = &["os.getenv", "os.environ.get"];
pub(super) const FALLBACK_FIX: &str =
    "require the secret from the environment or secret manager without a hardcoded fallback";

pub(super) fn non_empty_py_string(parsed: &ParsedFile, node: Option<Node<'_>>) -> Option<String> {
    let node = node.filter(|node| is_constant_string(*node))?;
    let content = parsed.node_text(node).trim_matches(['"', '\'']);
    (!content.is_empty()).then(|| content.to_string())
}

fn is_env_get_call(parsed: &ParsedFile, node: Node<'_>, bindings: &HashMap<String, String>) -> bool {
    if node.kind() != "call" {
        return false;
    }
    let callee = callee_of(&parsed.text, node);
    ENV_GET_CALLS.contains(&callee.as_ref())
        || qualified_callee(&callee, bindings).is_some_and(|qualified| ENV_GET_CALLS.contains(&qualified.as_str()))
}

fn call_arguments<'tree>(call: Node<'tree>) -> (Vec<Node<'tree>>, Vec<Node<'tree>>) {
    let Some(args_node) = call.child_by_field_name("arguments") else {
        return (Vec::new(), Vec::new());
    };
    let args = named_children(args_node);
    let positional = positional_arguments(&args);
    (args, positional)
}

fn env_call_key_and_default<'tree>(parsed: &ParsedFile, call: Node<'tree>) -> (Option<String>, Option<Node<'tree>>) {
    let (args, positional) = call_arguments(call);
    let Some(first) = positional.first() else {
        return (None, None);
    };
    let key = non_empty_py_string(parsed, Some(*first));
    let default = positional
        .get(1)
        .copied()
        .or_else(|| keyword_values(&parsed.text, &args).get("default").copied());
    (key, default)
}

fn env_call_hit(parsed: &ParsedFile, call: Node<'_>, bindings: &HashMap<String, String>) -> Option<String> {
    if !is_env_get_call(parsed, call, bindings) {
        return None;
    }
    let (key, default) = env_call_key_and_default(parsed, call);
    let key = key?;
    let has_fallback = non_empty_py_string(parsed, default).is_some();
    (is_secret_env_key(&key) && has_fallback).then_some(key)
}

fn boolean_or_hit(parsed: &ParsedFile, expression: Node<'_>, bindings: &HashMap<String, String>) -> Option<String> {
    if parsed.text_of(expression.child_by_field_name("operator")) != Some("or") {
        return None;
    }
    let right = expression.child_by_field_name("right");
    let left = expression
        .child_by_field_name("left")
        .filter(|left| is_env_get_call(parsed, *left, bindings))?;
    non_empty_py_string(parsed, right)?;
    let (key, _) = env_call_key_and_default(parsed, left);
    let key = key?;
    is_secret_env_key(&key).then_some(key)
}

fn fallback_finding(parsed: &ParsedFile, node: Node<'_>, key: &str) -> Finding {
    error_finding(
        parsed,
        node,
        format!("hardcoded fallback default for secret '{key}'; {FALLBACK_FIX}"),
    )
}

pub(super) fn py_env_fallback_findings(
    parsed: &ParsedFile,
    bindings: &HashMap<String, String>,
    calls: &[Node<'_>],
    findings: &mut Vec<Finding>,
) {
    findings.extend(
        calls
            .iter()
            .copied()
            .filter_map(|call| env_call_hit(parsed, call, bindings).map(|key| fallback_finding(parsed, call, &key))),
    );
    if !parsed.text.contains("or") {
        return;
    }
    findings.extend(
        parsed
            .nodes_of(&["boolean_operator"])
            .into_iter()
            .filter_map(|expression| {
                boolean_or_hit(parsed, expression, bindings).map(|key| fallback_finding(parsed, expression, &key))
            }),
    );
}
