use tree_sitter::Node;

use crate::checks::boundaries::execution_a::common::{compact_node, first_child_if};
use crate::checks::boundaries::execution_a::rust_imports::method_call;
use crate::syntax::ParsedFile;

const CLEANUP_REMOVAL_CALLS: &[&str] = &[
    "std::fs::remove_file",
    "std::fs::remove_dir",
    "std::fs::remove_dir_all",
    "tokio::fs::remove_file",
    "tokio::fs::remove_dir",
    "tokio::fs::remove_dir_all",
];

const CLEANUP_SEGMENTS: &[&str] = &["cleanup", "teardown", "prune", "purge", "gc", "sweep", "evict", "reap"];
const CLEANUP_PAIRS: &[&str] = &["clean_up", "tear_down"];

fn has_bounded_pair(name: &str, pair: &str) -> bool {
    name.match_indices(pair).any(|(start, _)| {
        let before_ok = start == 0 || name.as_bytes()[start - 1] == b'_';
        let end = start + pair.len();
        let after_ok = end == name.len() || name.as_bytes()[end] == b'_';
        before_ok && after_ok
    })
}

fn is_cleanup_function_name(name: &str) -> bool {
    name.split('_').any(|segment| CLEANUP_SEGMENTS.contains(&segment))
        || CLEANUP_PAIRS.iter().any(|pair| has_bounded_pair(name, pair))
}

fn node_within(container: Node<'_>, target: Node<'_>) -> bool {
    container.start_byte() <= target.start_byte() && target.end_byte() <= container.end_byte()
}

fn is_any_err_pattern(parsed: &ParsedFile, node: Node<'_>) -> bool {
    let pattern = first_child_if(node, &["match_pattern"]);
    if pattern.kind() != "tuple_struct_pattern" {
        return false;
    }
    let compact = compact_node(parsed, pattern);
    let Some((callee, _)) = compact.trim_start_matches("::").split_once('(') else {
        return false;
    };
    matches!(
        callee,
        "Err" | "Result::Err" | "std::result::Result::Err" | "core::result::Result::Err"
    )
}

fn is_drop_impl(parsed: &ParsedFile, node: Node<'_>) -> bool {
    let Some(trait_node) = node.child_by_field_name("trait") else {
        return false;
    };
    let name = parsed.compact_text(Some(trait_node));
    matches!(
        name.trim_start_matches("::"),
        "Drop" | "std::ops::Drop" | "core::ops::Drop"
    )
}

fn is_err_match_arm(parsed: &ParsedFile, ancestor: Node<'_>, node: Node<'_>) -> bool {
    ancestor
        .child_by_field_name("value")
        .is_some_and(|value| node_within(value, node))
        && ancestor
            .child_by_field_name("pattern")
            .is_some_and(|pattern| is_any_err_pattern(parsed, pattern))
}

fn is_err_if_consequence(parsed: &ParsedFile, ancestor: Node<'_>, node: Node<'_>) -> bool {
    let in_consequence = ancestor
        .child_by_field_name("consequence")
        .is_some_and(|consequence| node_within(consequence, node));
    if !in_consequence {
        return false;
    }
    let Some(condition) = ancestor.child_by_field_name("condition") else {
        return false;
    };
    if condition.kind() == "let_condition" {
        return condition
            .child_by_field_name("pattern")
            .is_some_and(|pattern| is_any_err_pattern(parsed, pattern));
    }
    condition.kind() == "call_expression"
        && method_call(parsed, condition).is_some_and(|(_, method)| method == "is_err")
}

fn is_err_combinator_closure(parsed: &ParsedFile, ancestor: Node<'_>) -> bool {
    let Some(args) = ancestor.parent().filter(|parent| parent.kind() == "arguments") else {
        return false;
    };
    let Some(call) = args.parent().filter(|parent| parent.kind() == "call_expression") else {
        return false;
    };
    method_call(parsed, call).is_some_and(|(_, method)| matches!(method, "inspect_err" | "map_err" | "or_else"))
}

fn is_cleanup_function(parsed: &ParsedFile, ancestor: Node<'_>) -> bool {
    ancestor
        .child_by_field_name("name")
        .is_some_and(|name| is_cleanup_function_name(parsed.node_text(name)))
}

fn is_err_rollback_context(parsed: &ParsedFile, node: Node<'_>) -> bool {
    std::iter::successors(node.parent(), |current| current.parent()).any(|ancestor| match ancestor.kind() {
        "impl_item" => is_drop_impl(parsed, ancestor),
        "function_item" => is_cleanup_function(parsed, ancestor),
        "match_arm" => is_err_match_arm(parsed, ancestor, node),
        "if_expression" => is_err_if_consequence(parsed, ancestor, node),
        "closure_expression" => is_err_combinator_closure(parsed, ancestor),
        _ => false,
    })
}

pub(super) fn is_cleanup_exemption(parsed: &ParsedFile, node: Node<'_>, fallible: &str) -> bool {
    CLEANUP_REMOVAL_CALLS.contains(&fallible) && is_err_rollback_context(parsed, node)
}
