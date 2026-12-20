use tree_sitter::Node;

use crate::reports::findings::Finding;
use crate::syntax::parsing::compact_str;
use crate::syntax::{ParsedFile, is_in_rust_test_scope};

use super::shared::{advance_cursor, path_finding};

const RUST_ABSOLUTE_ROOTS: &[&str] = &["/tmp/", "/Users/", "/home/", "/var/", "/etc/"];
const RUST_QUOTED_ROOTS: &[&str] = &["\"/tmp/", "\"/Users/", "\"/home/", "\"/var/", "\"/etc/"];
const RUST_PATH_CALLS: &[&str] = &["Path::new", "PathBuf::from", "File::open"];

fn has_quoted_root(text: &str) -> bool {
    RUST_QUOTED_ROOTS.iter().any(|root| text.contains(root))
}

fn may_have_rust_path_call(text: &str) -> bool {
    has_quoted_root(text)
        && text.contains("::")
        && (text.contains("Path") || text.contains("File") || text.contains("fs"))
}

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
    if !hardcoded || is_in_rust_test_scope(parsed, call) {
        return None;
    }
    Some(path_finding(parsed, call, &callee))
}

fn is_skipped_kind(kind: &str) -> bool {
    matches!(
        kind,
        "use_declaration"
            | "struct_item"
            | "enum_item"
            | "union_item"
            | "type_item"
            | "macro_invocation"
            | "macro_definition"
            | "attribute_item"
            | "inner_attribute_item"
            | "line_comment"
            | "block_comment"
            | "doc_comment"
            | "string_literal"
            | "raw_string_literal"
            | "extern_crate_declaration"
            | "foreign_mod_item"
    )
}

fn visit_rust_node(parsed: &ParsedFile, node: Node<'_>, findings: &mut Vec<Finding>) -> bool {
    if node.child_count() == 0 {
        return false;
    }
    match node.kind() {
        "call_expression" => {
            if let Some(found) = rust_call_finding(parsed, node) {
                findings.push(found);
            }
            true
        }
        "mod_item" | "function_item" => !is_in_rust_test_scope(parsed, node) && has_quoted_root(parsed.node_text(node)),
        kind if is_skipped_kind(kind) => false,
        _ => true,
    }
}

pub(super) fn rust_findings(parsed: &ParsedFile) -> Vec<Finding> {
    if !may_have_rust_path_call(&parsed.text) {
        return Vec::new();
    }
    let mut findings = Vec::new();
    let mut cursor = parsed.tree.root_node().walk();
    loop {
        if visit_rust_node(parsed, cursor.node(), &mut findings) && cursor.goto_first_child() {
            continue;
        }
        if !advance_cursor(&mut cursor) {
            break;
        }
    }
    findings
}
