mod bindings;
mod extractors;
mod routes;
mod scopes;

pub use bindings::RustBindings;
pub use routes::RouteContext;
pub use scopes::RustScopes;

use tree_sitter::Node;

use crate::syntax::ParsedFile;
use crate::syntax::parsing::subtree_nodes;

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
    let path = path_text(parsed, function);
    if parsed.node_text(function).starts_with("::") && !path.starts_with("::") {
        return format!("::{path}");
    }
    path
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

pub fn in_nested_mod(node: Node<'_>) -> bool {
    std::iter::successors(node.parent(), |current| current.parent()).any(|current| current.kind() == "mod_item")
}

pub fn has_import(parsed: &ParsedFile, roots: &[&str]) -> bool {
    let has_mod = parsed.rust_semantics().has_mod_item;
    parsed.nodes_of(&["use_declaration"]).into_iter().any(|declaration| {
        if in_test_scope(parsed, declaration) || (has_mod && in_nested_mod(declaration)) {
            return false;
        }
        let text = parsed.node_text(declaration);
        roots.iter().any(|root| import_root(text, root))
    })
}

pub fn in_test_scope(parsed: &ParsedFile, node: Node<'_>) -> bool {
    parsed.rust_semantics().in_test_scope(parsed, node)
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
    let mut function = field;
    while let Some(parent) = function.parent().filter(|node| node.kind() == "generic_function") {
        function = parent;
    }
    function
        .parent()
        .filter(|parent| parent.kind() == "call_expression" && parent.child_by_field_name("function") == Some(function))
}

pub fn call_arguments<'tree>(call: Node<'tree>) -> Vec<Node<'tree>> {
    let Some(arguments) = call.child_by_field_name("arguments") else {
        return Vec::new();
    };
    let mut cursor = arguments.walk();
    arguments
        .named_children(&mut cursor)
        .filter(|node| !matches!(node.kind(), "line_comment" | "block_comment"))
        .collect()
}

pub fn first_argument<'tree>(call: Node<'tree>) -> Option<Node<'tree>> {
    let arguments = call.child_by_field_name("arguments")?;
    let mut cursor = arguments.walk();
    arguments
        .named_children(&mut cursor)
        .find(|node| !matches!(node.kind(), "line_comment" | "block_comment"))
}

pub fn string_value<'a>(parsed: &'a ParsedFile, node: Node<'_>) -> Option<&'a str> {
    if !matches!(node.kind(), "string_literal" | "raw_string_literal") {
        return None;
    }
    let raw = parsed.node_text(node);
    let quote = raw.find('"')?;
    let hashes = raw.as_bytes()[..quote].iter().filter(|byte| **byte == b'#').count();
    raw.get(quote + 1..raw.len().checked_sub(1 + hashes)?)
}

pub fn first_string<'a>(parsed: &'a ParsedFile, call: Node<'_>) -> Option<&'a str> {
    if call.kind() == "macro_invocation" {
        let mut cursor = call.walk();
        let tokens = call
            .named_children(&mut cursor)
            .find(|child| child.kind() == "token_tree")?;
        return subtree_nodes(tokens)
            .into_iter()
            .find_map(|node| string_value(parsed, node));
    }
    string_value(parsed, first_argument(call)?)
}

pub fn is_usize_max(parsed: &ParsedFile, node: Node<'_>) -> bool {
    matches!(
        compact(parsed, Some(node)).trim_start_matches("::"),
        "usize::MAX" | "std::usize::MAX" | "core::usize::MAX"
    )
}
