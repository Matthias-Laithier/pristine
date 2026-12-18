use tree_sitter::Node;

use crate::checks::boundaries::execution_a::common;
use crate::checks::boundaries::execution_b::rust_safety::is_in_rust_test_scope;
use crate::syntax::ParsedFile;
use crate::syntax::parsing::owned_nodes;

const SLEEP_CALLS: &[&str] = &[
    "thread::sleep",
    "std::thread::sleep",
    "tokio::time::sleep",
    "async_std::task::sleep",
];
const RETRY_WORDS: &[&str] = &["retry", "attempt", "backoff"];
const ASSIGNMENT_KINDS: &[&str] = &["assignment_expression", "compound_assignment_expr"];

fn retry_word(text: &str) -> bool {
    let lowered = text.to_ascii_lowercase();
    RETRY_WORDS.iter().any(|word| lowered.contains(word))
}

pub(super) fn has_retry_identifier(parsed: &ParsedFile, root: Node<'_>) -> bool {
    std::iter::once(root)
        .chain(owned_nodes(root, &[]))
        .any(|node| node.kind() == "identifier" && retry_word(parsed.node_text(node)))
}

fn is_err_tuple(parsed: &ParsedFile, node: Node<'_>) -> bool {
    if node.kind() != "tuple_struct_pattern" {
        return false;
    }
    let name = common::compact(parsed, node.child_by_field_name("type"));
    matches!(
        name.trim_start_matches("::"),
        "Err" | "Result::Err" | "std::result::Result::Err" | "core::result::Result::Err"
    )
}

fn is_err_pattern(parsed: &ParsedFile, pattern: Option<Node<'_>>) -> bool {
    pattern.is_some_and(|root| {
        std::iter::once(root)
            .chain(owned_nodes(root, &[]))
            .any(|node| is_err_tuple(parsed, node))
    })
}

pub(super) fn is_method_call(parsed: &ParsedFile, node: Node<'_>, method: &str) -> bool {
    if node.kind() != "call_expression" {
        return false;
    }
    let function = node.child_by_field_name("function");
    let matches_method = function.is_some_and(|function| {
        function.kind() == "field_expression" && common::text(parsed, function.child_by_field_name("field")) == method
    });
    matches_method
        && node
            .child_by_field_name("arguments")
            .is_some_and(|arguments| arguments.named_child_count() == 0)
}

pub(super) fn has_error_branch(parsed: &ParsedFile, nodes: &[Node<'_>]) -> bool {
    nodes.iter().any(|node| match node.kind() {
        "match_arm" | "let_condition" => is_err_pattern(parsed, node.child_by_field_name("pattern")),
        "call_expression" => is_method_call(parsed, *node, "is_err"),
        _ => false,
    })
}

pub(super) fn is_sleep_call(parsed: &ParsedFile, node: Node<'_>) -> bool {
    if node.kind() != "call_expression" {
        return false;
    }
    let callee = common::compact(parsed, node.child_by_field_name("function"));
    SLEEP_CALLS.contains(&callee.trim_start_matches("::"))
}

pub(super) fn has_counter_assignment(parsed: &ParsedFile, nodes: &[Node<'_>]) -> bool {
    nodes.iter().any(|node| {
        ASSIGNMENT_KINDS.contains(&node.kind())
            && node
                .child_by_field_name("left")
                .is_some_and(|left| has_retry_identifier(parsed, left))
    })
}

pub(super) fn in_test_scope(parsed: &ParsedFile, node: Node<'_>) -> bool {
    is_in_rust_test_scope(parsed, node)
        || std::iter::successors(Some(node), |item| item.parent())
            .any(|item| item.kind() == "mod_item" && common::text(parsed, item.child_by_field_name("name")) == "tests")
}
