use tree_sitter::Node;

use super::{error, mentions_any};
use crate::checks::boundaries::data_flow::common::{compact, push_line};
use crate::clients::literals::string_content;
use crate::reports::findings::Finding;
use crate::syntax::ParsedFile;

const TEST_ENV_KEYS: &[&str] = &["VITEST", "JEST_WORKER_ID", "TESTING", "TEST_MODE"];
const ENV_EQ_OPS: &[&str] = &["===", "!==", "==", "!="];
const TEST_VALUES: &[&str] = &["test", "testing"];

fn env_target<'a>(parsed: &'a ParsedFile, node: Node<'_>) -> Option<&'a str> {
    let raw = parsed.text_of(node.child_by_field_name("object"))?;
    if !raw.contains("env") && !raw.contains("globalThis") {
        return None;
    }
    let object = compact(raw);
    match object.as_ref() {
        "process.env" => Some("process.env"),
        "import.meta.env" => Some("import.meta.env"),
        "globalThis" => Some("globalThis"),
        _ => None,
    }
}

fn env_key(parsed: &ParsedFile, node: Node<'_>) -> Option<String> {
    if node.kind() == "member_expression" {
        return Some(
            parsed
                .text_of(node.child_by_field_name("property"))
                .unwrap_or("")
                .to_string(),
        );
    }
    if node.kind() == "subscript_expression" {
        return string_content(parsed, node.child_by_field_name("index"));
    }
    None
}

fn is_mode_ref(parsed: &ParsedFile, node: Node<'_>) -> bool {
    let Some(object) = env_target(parsed, node) else {
        return false;
    };
    let Some(key) = env_key(parsed, node) else {
        return false;
    };
    (object == "process.env" && key == "NODE_ENV") || (object == "import.meta.env" && key == "MODE")
}

fn is_test_literal(parsed: &ParsedFile, node: Node<'_>) -> bool {
    string_content(parsed, Some(node)).is_some_and(|value| TEST_VALUES.contains(&value.to_lowercase().as_str()))
}

fn direct_label(parsed: &ParsedFile, node: Node<'_>) -> Option<String> {
    let object = env_target(parsed, node)?;
    let key = env_key(parsed, node)?;
    let keys = match object {
        "process.env" => TEST_ENV_KEYS,
        "import.meta.env" => &["VITEST"],
        _ => &["__TEST__"],
    };
    keys.contains(&key.as_str()).then(|| format!("{object}.{key}"))
}

fn mode_test(parsed: &ParsedFile, left: Node<'_>, right: Node<'_>) -> bool {
    (is_mode_ref(parsed, left) && is_test_literal(parsed, right))
        || (is_mode_ref(parsed, right) && is_test_literal(parsed, left))
}

fn scan_comparisons(parsed: &ParsedFile, findings: &mut Vec<Finding>, reported: &mut Vec<usize>) {
    for node in parsed.nodes_of(&["binary_expression"]) {
        let operator = parsed.text_of(node.child_by_field_name("operator")).unwrap_or("");
        if !ENV_EQ_OPS.contains(&operator) {
            continue;
        }
        let (Some(left), Some(right)) = (node.child_by_field_name("left"), node.child_by_field_name("right")) else {
            continue;
        };
        if mode_test(parsed, left, right) {
            push_line(
                findings,
                reported,
                error(parsed, node, "branches on test environment mode"),
            );
        }
    }
}

fn scan_labels(parsed: &ParsedFile, findings: &mut Vec<Finding>, reported: &mut Vec<usize>) {
    for node in parsed.nodes_of(&["member_expression", "subscript_expression"]) {
        let Some(label) = direct_label(parsed, node) else {
            continue;
        };
        let detail = format!("reads test-runtime indicator '{label}'");
        push_line(findings, reported, error(parsed, node, &detail));
    }
}

pub(super) fn scan(parsed: &ParsedFile, findings: &mut Vec<Finding>) {
    let mut reported: Vec<usize> = Vec::new();
    if parsed.text.contains("NODE_ENV") || parsed.text.contains("MODE") {
        scan_comparisons(parsed, findings, &mut reported);
    }
    if mentions_any(&parsed.text, TEST_ENV_KEYS) || parsed.text.contains("__TEST__") {
        scan_labels(parsed, findings, &mut reported);
    }
}
