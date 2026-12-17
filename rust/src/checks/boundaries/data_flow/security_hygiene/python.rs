//! SAFE-38 Python hardcoded secret fallbacks and exception exposure.

use std::collections::HashMap;

use tree_sitter::Node;

use super::patterns::{error_finding, is_secret_env_key};
use super::python_errors::scan_python_http_errors;
use crate::reports::findings::Finding;
use crate::syntax::calls::callee_of;
use crate::syntax::python_calls::{keyword_values, positional_arguments, qualified_callee};
use crate::syntax::python_strings::is_constant_string;
use crate::syntax::{ParsedFile, named_children};

const ENV_GET_CALLS: &[&str] = &["os.getenv", "os.environ.get"];
const FALLBACK_FIX: &str = "require the secret from the environment or secret manager without a hardcoded fallback";

fn non_empty_py_string(parsed: &ParsedFile, node: Option<Node<'_>>) -> Option<String> {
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

fn env_call_key_and_default<'tree>(parsed: &ParsedFile, call: Node<'tree>) -> (Option<String>, Option<Node<'tree>>) {
    let Some(args_node) = call.child_by_field_name("arguments") else {
        return (None, None);
    };
    let args = named_children(args_node);
    let positional = positional_arguments(&args);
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

fn settings_default_literal(parsed: &ParsedFile, value: Option<Node<'_>>) -> Option<String> {
    if let Some(direct) = non_empty_py_string(parsed, value) {
        return Some(direct);
    }
    let value = value.filter(|node| node.kind() == "call")?;
    let tail = callee_of(&parsed.text, value)
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_string();
    let args_node = value.child_by_field_name("arguments")?;
    let args = named_children(args_node);
    let positional = positional_arguments(&args);
    if tail == "SecretStr" {
        return non_empty_py_string(parsed, positional.first().copied());
    }
    if tail == "Field" {
        let target = positional
            .first()
            .copied()
            .or_else(|| keyword_values(&parsed.text, &args).get("default").copied());
        return non_empty_py_string(parsed, target);
    }
    None
}

fn is_base_settings_class(parsed: &ParsedFile, class: Node<'_>, bindings: &HashMap<String, String>) -> bool {
    let Some(bases) = class.child_by_field_name("superclasses") else {
        return false;
    };
    named_children(bases).into_iter().any(|base| {
        let raw = parsed.node_text(base);
        let qualified = qualified_callee(raw, bindings).unwrap_or_else(|| raw.to_string());
        qualified.rsplit('.').next().unwrap_or("") == "BaseSettings"
    })
}

fn py_env_fallback_findings(parsed: &ParsedFile, bindings: &HashMap<String, String>, findings: &mut Vec<Finding>) {
    for call in parsed.nodes_of(&["call"]) {
        if !is_env_get_call(parsed, call, bindings) {
            continue;
        }
        let (key, default) = env_call_key_and_default(parsed, call);
        if let Some(key) = key {
            if is_secret_env_key(&key) && non_empty_py_string(parsed, default).is_some() {
                findings.push(error_finding(
                    parsed,
                    call,
                    format!("hardcoded fallback default for secret '{key}'; {FALLBACK_FIX}"),
                ));
            }
        }
    }
    for expression in parsed.nodes_of(&["boolean_operator"]) {
        if parsed.text_of(expression.child_by_field_name("operator")) != Some("or") {
            continue;
        }
        let left = expression.child_by_field_name("left");
        let right = expression.child_by_field_name("right");
        let Some(left) = left.filter(|left| is_env_get_call(parsed, *left, bindings)) else {
            continue;
        };
        if non_empty_py_string(parsed, right).is_none() {
            continue;
        }
        let (key, _) = env_call_key_and_default(parsed, left);
        if let Some(key) = key {
            if is_secret_env_key(&key) {
                findings.push(error_finding(
                    parsed,
                    expression,
                    format!("hardcoded fallback default for secret '{key}'; {FALLBACK_FIX}"),
                ));
            }
        }
    }
}

fn settings_field_finding(parsed: &ParsedFile, stmt: Node<'_>) -> Option<Finding> {
    let assign = if stmt.kind() == "expression_statement" {
        if stmt.named_child_count() == 0 {
            return None;
        }
        stmt.named_child(0)?
    } else {
        stmt
    };
    if assign.kind() != "assignment" {
        return None;
    }
    let Some(left) = assign
        .child_by_field_name("left")
        .filter(|left| left.kind() == "identifier")
    else {
        return None;
    };
    let name = parsed.node_text(left);
    if !is_secret_env_key(name) || settings_default_literal(parsed, assign.child_by_field_name("right")).is_none() {
        return None;
    }
    Some(error_finding(
        parsed,
        assign,
        format!("hardcoded default on BaseSettings secret '{name}'; {FALLBACK_FIX}"),
    ))
}

fn py_settings_fallback_findings(parsed: &ParsedFile, bindings: &HashMap<String, String>, findings: &mut Vec<Finding>) {
    for class in parsed.nodes_of(&["class_definition"]) {
        if !is_base_settings_class(parsed, class, bindings) {
            continue;
        }
        let Some(body) = class.child_by_field_name("body") else {
            continue;
        };
        for stmt in named_children(body) {
            if let Some(finding) = settings_field_finding(parsed, stmt) {
                findings.push(finding);
            }
        }
    }
}

pub fn scan_python_defaults_and_errors(
    parsed: &ParsedFile,
    bindings: &HashMap<String, String>,
    findings: &mut Vec<Finding>,
) {
    let text = &parsed.text;
    if text.contains("getenv") || text.contains("environ") {
        py_env_fallback_findings(parsed, bindings, findings);
    }
    if text.contains("BaseSettings") {
        py_settings_fallback_findings(parsed, bindings, findings);
    }
    if text.contains("HTTPException")
        || text.contains("format_exc")
        || (text.contains("except")
            && ["Response", "jsonify", "make_response"]
                .iter()
                .any(|token| text.contains(token)))
    {
        scan_python_http_errors(parsed, bindings, findings);
    }
}
