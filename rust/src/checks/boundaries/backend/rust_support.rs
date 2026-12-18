use tree_sitter::Node;

use crate::checks::boundaries::execution_b::rust_safety::is_in_rust_test_scope;
use crate::syntax::ParsedFile;

pub fn compact(parsed: &ParsedFile, node: Option<Node<'_>>) -> String {
    parsed.compact_text(node).into_owned()
}

pub fn function_node<'tree>(call: Node<'tree>) -> Option<Node<'tree>> {
    let mut function = if call.kind() == "macro_invocation" {
        call.child_by_field_name("macro")?
    } else {
        call.child_by_field_name("function")?
    };
    while function.kind() == "generic_function" {
        function = function.child_by_field_name("function")?;
    }
    Some(function)
}

fn path_text(parsed: &ParsedFile, node: Node<'_>) -> String {
    match node.kind() {
        "generic_function" | "generic_type" | "generic_type_with_turbofish" => node
            .child_by_field_name("function")
            .or_else(|| node.child_by_field_name("type"))
            .map(|inner| path_text(parsed, inner))
            .unwrap_or_default(),
        "scoped_identifier" | "scoped_type_identifier" => {
            let path = node
                .child_by_field_name("path")
                .map(|inner| path_text(parsed, inner))
                .unwrap_or_default();
            let name = compact(parsed, node.child_by_field_name("name"));
            if path.is_empty() {
                name
            } else {
                format!("{path}::{name}")
            }
        }
        "field_expression" => {
            let value = node
                .child_by_field_name("value")
                .map(|inner| path_text(parsed, inner))
                .unwrap_or_default();
            let field = compact(parsed, node.child_by_field_name("field"));
            format!("{value}.{field}")
        }
        _ => compact(parsed, Some(node)),
    }
}

pub fn callee(parsed: &ParsedFile, call: Node<'_>) -> String {
    let Some(function) = function_node(call) else {
        return String::new();
    };
    path_text(parsed, function).trim_start_matches("::").to_string()
}

pub fn method(parsed: &ParsedFile, call: Node<'_>) -> Option<String> {
    let function = function_node(call)?;
    (function.kind() == "field_expression").then(|| compact(parsed, function.child_by_field_name("field")))
}

pub fn path_matches(value: &str, target: &str) -> bool {
    value == target || value.strip_suffix(target).is_some_and(|prefix| prefix.ends_with("::"))
}

fn import_root(text: &str, root: &str) -> bool {
    let Some(start) = text.find("use") else {
        return false;
    };
    let rest = text[start + 3..].trim_start().trim_start_matches("::");
    let Some(after) = rest.strip_prefix(root) else {
        return false;
    };
    after
        .chars()
        .next()
        .is_none_or(|character| character == ':' || character == ';' || character.is_whitespace())
}

pub fn has_import(parsed: &ParsedFile, roots: &[&str]) -> bool {
    parsed.nodes_of(&["use_declaration"]).into_iter().any(|declaration| {
        let text = parsed.node_text(declaration);
        roots.iter().any(|root| import_root(text, root))
    })
}

pub fn in_test_scope(parsed: &ParsedFile, node: Node<'_>) -> bool {
    if is_in_rust_test_scope(parsed, node) {
        return true;
    }
    std::iter::successors(Some(node), |current| current.parent()).any(|current| {
        current.kind() == "mod_item"
            && current
                .child_by_field_name("name")
                .is_some_and(|name| parsed.node_text(name) == "tests")
    })
}

pub fn in_loop_body(loop_node: Node<'_>, node: Node<'_>) -> bool {
    loop_node
        .child_by_field_name("body")
        .is_some_and(|body| body.start_byte() <= node.start_byte() && node.end_byte() <= body.end_byte())
}

pub fn chain_parent(call: Node<'_>) -> Option<Node<'_>> {
    let field = call
        .parent()
        .filter(|parent| parent.kind() == "field_expression" && parent.child_by_field_name("value") == Some(call))?;
    field
        .parent()
        .filter(|parent| parent.kind() == "call_expression" && parent.child_by_field_name("function") == Some(field))
}
