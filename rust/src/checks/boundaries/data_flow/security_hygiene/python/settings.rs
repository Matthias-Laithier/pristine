use std::collections::HashMap;

use tree_sitter::Node;

use super::super::{error_finding, is_secret_env_key};
use super::env::{FALLBACK_FIX, non_empty_py_string};
use crate::checks::boundaries::data_flow::common::{assignment_statement, class_findings};
use crate::reports::findings::Finding;
use crate::syntax::calls::callee_of;
use crate::syntax::python_calls::{keyword_values, positional_arguments, qualified_callee};
use crate::syntax::{ParsedFile, named_children};

fn first_positional<'tree>(parsed: &ParsedFile, call: Node<'tree>, name: &str) -> Option<Node<'tree>> {
    let args_node = call.child_by_field_name("arguments")?;
    let args = named_children(args_node);
    positional_arguments(&args)
        .first()
        .copied()
        .or_else(|| keyword_values(&parsed.text, &args).get(name).copied())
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
    if tail == "SecretStr" {
        let args_node = value.child_by_field_name("arguments")?;
        let positional = positional_arguments(&named_children(args_node));
        return non_empty_py_string(parsed, positional.first().copied());
    }
    if tail != "Field" {
        return None;
    }
    let target = first_positional(parsed, value, "default");
    non_empty_py_string(parsed, target)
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

fn settings_field_finding(parsed: &ParsedFile, stmt: Node<'_>) -> Option<Finding> {
    let assign = assignment_statement(stmt)?;
    let left = assign
        .child_by_field_name("left")
        .filter(|left| left.kind() == "identifier")?;
    let name = parsed.node_text(left);
    if !is_secret_env_key(name) || settings_default_literal(parsed, assign.child_by_field_name("right")).is_none() {
        return None;
    }
    let message = format!("hardcoded default on BaseSettings secret '{name}'; {FALLBACK_FIX}");
    Some(error_finding(parsed, assign, message))
}

pub(super) fn py_settings_fallback_findings(
    parsed: &ParsedFile,
    bindings: &HashMap<String, String>,
    findings: &mut Vec<Finding>,
) {
    let find_setting = |stmt| settings_field_finding(parsed, stmt);
    for class in parsed.nodes_of(&["class_definition"]) {
        if is_base_settings_class(parsed, class, bindings) {
            class_findings(class, findings, &find_setting);
        }
    }
}
