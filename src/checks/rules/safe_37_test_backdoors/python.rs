use std::collections::HashMap;

use tree_sitter::Node;

use super::error;
use crate::checks::boundaries::data_flow::common::compact;
use crate::checks::boundaries::data_flow::common::push_line;
use crate::reports::findings::Finding;
use crate::syntax::calls::callee_of;
use crate::syntax::python_calls::{import_bindings, qualified_callee};
use crate::syntax::python_strings::is_constant_string;
use crate::syntax::{ParsedFile, named_children};

const TEST_MODULES: &[&str] = &["pytest", "unittest", "_pytest"];
const TEST_ENV_KEYS: &[&str] = &[
    "PYTEST_CURRENT_TEST",
    "TESTING",
    "TEST_MODE",
    "IS_TEST",
    "UNIT_TEST",
    "IN_TEST",
];
const ENV_NAME_KEYS: &[&str] = &["ENV", "APP_ENV", "ENVIRONMENT", "NODE_ENV"];
const ENV_CALLS: &[&str] = &["os.getenv", "os.environ.get"];
const TEST_VALUES: &[&str] = &["test", "testing"];
const TRANSFORMS: &[&str] = &["lower", "upper", "strip"];

type Bindings = HashMap<String, String>;

fn py_string(parsed: &ParsedFile, node: Option<Node<'_>>) -> Option<String> {
    let node = node.filter(|node| is_constant_string(*node))?;
    Some(parsed.node_text(node).trim_matches(['"', '\'']).to_string())
}

fn is_env_call(callee: &str, bindings: &Bindings) -> bool {
    ENV_CALLS.contains(&callee)
        || qualified_callee(callee, bindings).is_some_and(|qualified| ENV_CALLS.contains(&qualified.as_str()))
}

fn py_call_env_key(parsed: &ParsedFile, node: Node<'_>, bindings: &Bindings) -> Option<String> {
    if !is_env_call(&callee_of(&parsed.text, node), bindings) {
        return None;
    }
    let arguments = node.child_by_field_name("arguments")?;
    if arguments.named_child_count() == 0 {
        return None;
    }
    py_string(parsed, arguments.named_child(0))
}

fn is_environ_subscript(parsed: &ParsedFile, node: Node<'_>, bindings: &Bindings) -> bool {
    if node.kind() != "subscript" {
        return false;
    }
    let value = compact(parsed.text_of(node.child_by_field_name("value")).unwrap_or(""));
    let value_text = value.as_ref();
    value_text == "os.environ" || qualified_callee(value_text, bindings).as_deref() == Some("os.environ")
}

fn is_write_target(node: Node<'_>) -> bool {
    let Some(parent) = node.parent() else {
        return false;
    };
    let write_field = match parent.kind() {
        "assignment" | "augmented_assignment" => Some("left"),
        _ => None,
    };
    let written = write_field
        .and_then(|field| parent.child_by_field_name(field))
        .is_some_and(|target| target == node);
    written || parent.kind() == "delete_statement"
}

fn py_env_read_key(parsed: &ParsedFile, node: Node<'_>, bindings: &Bindings) -> Option<String> {
    if node.kind() == "call" {
        return py_call_env_key(parsed, node, bindings);
    }
    if !is_environ_subscript(parsed, node, bindings) || is_write_target(node) {
        return None;
    }
    py_string(parsed, node.child_by_field_name("subscript"))
}

fn unwrap_py_env_expr(parsed: &ParsedFile, node: Node<'_>, bindings: &Bindings) -> Option<String> {
    if let Some(key) = py_env_read_key(parsed, node, bindings) {
        return Some(key);
    }
    if node.kind() != "call" {
        return None;
    }
    let function = node
        .child_by_field_name("function")
        .filter(|fun| fun.kind() == "attribute")?;
    if !TRANSFORMS.contains(&parsed.text_of(function.child_by_field_name("attribute")).unwrap_or("")) {
        return None;
    }
    py_env_read_key(parsed, function.child_by_field_name("object")?, bindings)
}

fn is_test_literal(parsed: &ParsedFile, node: Node<'_>) -> bool {
    py_string(parsed, Some(node)).is_some_and(|item| TEST_VALUES.contains(&item.to_lowercase().as_str()))
}

fn is_test_value_node(parsed: &ParsedFile, node: Node<'_>) -> bool {
    if py_string(parsed, Some(node)).is_some() {
        return is_test_literal(parsed, node);
    }
    matches!(node.kind(), "tuple" | "list" | "set")
        && named_children(node)
            .into_iter()
            .any(|child| is_test_literal(parsed, child))
}

fn membership_detail(parsed: &ParsedFile, left: Node<'_>, right: Node<'_>, bindings: &Bindings) -> Option<String> {
    let key = py_string(parsed, Some(left))?;
    let target = compact(parsed.text_of(Some(right)).unwrap_or(""));
    if TEST_MODULES.contains(&key.as_str()) && target == "sys.modules" {
        return Some(format!("checks '{key}' in sys.modules"));
    }
    let environ = target == "os.environ" || qualified_callee(&target, bindings).as_deref() == Some("os.environ");
    (TEST_ENV_KEYS.contains(&key.as_str()) && environ).then(|| format!("checks test env var '{key}'"))
}

fn comparison_operator_flags(node: Node<'_>) -> (bool, bool) {
    let mut has_in = false;
    let mut has_eq = false;
    for index in 0..node.child_count() {
        let Some(child) = node.child(index) else {
            continue;
        };
        if child.is_named() {
            continue;
        }
        has_in |= matches!(child.kind(), "in" | "not in");
        has_eq |= matches!(child.kind(), "==" | "!=");
    }
    (has_in, has_eq)
}

fn mode_comparison_detail(parsed: &ParsedFile, left: Node<'_>, right: Node<'_>, bindings: &Bindings) -> Option<String> {
    [(left, right), (right, left)]
        .into_iter()
        .find_map(|(expression, value)| {
            let key = unwrap_py_env_expr(parsed, expression, bindings)?;
            let matches = ENV_NAME_KEYS.contains(&key.as_str()) && is_test_value_node(parsed, value);
            matches.then(|| format!("branches on {key} test mode"))
        })
}

fn python_comparison_finding(parsed: &ParsedFile, node: Node<'_>, bindings: &Bindings) -> Option<Finding> {
    let count = node.named_child_count();
    if count < 2 {
        return None;
    }
    let (left, right) = (node.named_child(0)?, node.named_child((count - 1) as u32)?);
    let (has_in, has_eq) = comparison_operator_flags(node);
    let detail = if has_in {
        membership_detail(parsed, left, right, bindings)
    } else {
        None
    };
    let detail =
        detail.or_else(|| (has_in || has_eq).then(|| mode_comparison_detail(parsed, left, right, bindings))?);
    detail.map(|detail| error(parsed, node, &detail))
}

fn scan_calls(parsed: &ParsedFile, bindings: &Bindings, findings: &mut Vec<Finding>, reported: &mut Vec<usize>) {
    if !super::mentions_any(&parsed.text, TEST_ENV_KEYS) {
        return;
    }
    for node in parsed.nodes_of(&["call", "subscript"]) {
        let Some(key) = py_env_read_key(parsed, node, bindings) else {
            continue;
        };
        if TEST_ENV_KEYS.contains(&key.as_str()) {
            let detail = format!("reads test env var '{key}'");
            push_line(findings, reported, error(parsed, node, &detail));
        }
    }
}

pub fn scan(parsed: &ParsedFile, findings: &mut Vec<Finding>) {
    let bindings = import_bindings(parsed);
    let mut reported: Vec<usize> = Vec::new();
    for node in parsed.nodes_of(&["comparison_operator"]) {
        if let Some(finding) = python_comparison_finding(parsed, node, &bindings) {
            push_line(findings, &mut reported, finding);
        }
    }
    scan_calls(parsed, &bindings, findings, &mut reported);
}
