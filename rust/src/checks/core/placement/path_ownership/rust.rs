use tree_sitter::Node;

use crate::checks::core::placement::common::is_cfg_test_attribute;
use crate::reports::findings::Finding;
use crate::syntax::parsing::compact_str;
use crate::syntax::{ParsedFile, named_children};

use super::shared::path_finding;

const RUST_ABSOLUTE_ROOTS: &[&str] = &["/tmp/", "/Users/", "/home/", "/var/", "/etc/"];
const RUST_PATH_CALLS: &[&str] = &["Path::new", "PathBuf::from", "File::open"];

fn rust_literal_content<'a>(parsed: &'a ParsedFile, node: Node<'_>) -> Option<&'a str> {
    if !matches!(node.kind(), "string_literal" | "raw_string_literal") {
        return None;
    }
    let raw = parsed.node_text(node);
    let quote = raw.find('"')?;
    let hashes = raw.as_bytes()[..quote].iter().filter(|byte| **byte == b'#').count();
    raw.get(quote + 1..raw.len().checked_sub(1 + hashes)?)
}

fn is_rust_path_call(callee: &str) -> bool {
    RUST_PATH_CALLS.iter().any(|call| callee.ends_with(call)) || callee.starts_with("fs::") || callee.contains("::fs::")
}

fn unwrap_rust_argument(mut node: Node<'_>) -> Node<'_> {
    while matches!(node.kind(), "reference_expression" | "parenthesized_expression") {
        let Some(inner) = node.named_child(0) else {
            break;
        };
        node = inner;
    }
    node
}

fn has_inner_cfg_test(parsed: &ParsedFile, container: Node<'_>) -> bool {
    named_children(container)
        .into_iter()
        .any(|child| child.kind() == "inner_attribute_item" && is_cfg_test_attribute(parsed.node_text(child)))
}

fn has_cfg_previous(parsed: &ParsedFile, container: Node<'_>) -> bool {
    let mut sibling = container.prev_sibling();
    while let Some(previous) = sibling {
        if matches!(previous.kind(), "line_comment" | "block_comment") {
            sibling = previous.prev_sibling();
            continue;
        }
        if previous.kind() != "attribute_item" {
            break;
        }
        if is_cfg_test_attribute(parsed.node_text(previous)) {
            return true;
        }
        sibling = previous.prev_sibling();
    }
    false
}

fn in_cfg_test(parsed: &ParsedFile, node: Node<'_>) -> bool {
    if !parsed.text.contains("cfg") {
        return false;
    }
    let mut current = Some(node);
    while let Some(container) = current {
        if matches!(container.kind(), "source_file" | "declaration_list") && has_inner_cfg_test(parsed, container) {
            return true;
        }
        if has_cfg_previous(parsed, container) {
            return true;
        }
        current = container.parent();
    }
    false
}

fn rust_call_finding(parsed: &ParsedFile, call: Node<'_>) -> Option<Finding> {
    let function = call.child_by_field_name("function")?;
    let callee = compact_str(parsed.node_text(function));
    if !is_rust_path_call(callee.as_ref()) {
        return None;
    }
    let argument = call
        .child_by_field_name("arguments")
        .and_then(|arguments| arguments.named_child(0))?;
    let hardcoded = rust_literal_content(parsed, unwrap_rust_argument(argument))
        .is_some_and(|value| RUST_ABSOLUTE_ROOTS.iter().any(|root| value.starts_with(root)));
    if !hardcoded || in_cfg_test(parsed, call) {
        return None;
    }
    Some(path_finding(parsed, call, &callee))
}

pub(super) fn rust_findings(parsed: &ParsedFile) -> Vec<Finding> {
    let text = &parsed.text;
    if !RUST_ABSOLUTE_ROOTS.iter().any(|root| text.contains(root)) || !text.contains("::") {
        return Vec::new();
    }
    parsed
        .nodes_of(&["call_expression"])
        .into_iter()
        .filter_map(|call| rust_call_finding(parsed, call))
        .collect()
}
