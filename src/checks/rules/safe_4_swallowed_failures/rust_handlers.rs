use tree_sitter::Node;

use crate::checks::boundaries::execution_a::common;
use crate::syntax::ParsedFile;

fn rust_err_pattern(parsed: &ParsedFile, node: Node<'_>) -> bool {
    let pattern = common::first_child_if(node, &["match_pattern"]);
    if pattern.kind() != "tuple_struct_pattern" {
        return false;
    }
    let compact = common::compact_node(parsed, pattern);
    let compact = compact.trim_start_matches("::");
    let Some((callee, arguments)) = compact.split_once('(') else {
        return false;
    };
    let Some(arguments) = arguments.strip_suffix(')') else {
        return false;
    };
    matches!(
        callee,
        "Err" | "Result::Err" | "std::result::Result::Err" | "core::result::Result::Err"
    ) && !arguments.is_empty()
        && arguments
            .split(',')
            .filter(|argument| !argument.is_empty())
            .all(|argument| argument.starts_with('_'))
}

fn rust_empty_block(node: Node<'_>) -> bool {
    if node.kind() != "block" {
        return false;
    }
    if node.named_child_count() == 0 {
        return true;
    }
    let mut cursor = node.walk();
    node.named_children(&mut cursor)
        .all(|child| matches!(child.kind(), "line_comment" | "block_comment" | "doc_comment"))
}

pub(super) fn rust_match_message(parsed: &ParsedFile, node: Node<'_>) -> Option<String> {
    let empty = node
        .child_by_field_name("value")
        .is_some_and(|value| rust_empty_block(value) || value.kind() == "unit_expression");
    if !empty {
        return None;
    }
    let matches_err = node
        .child_by_field_name("pattern")
        .is_some_and(|pattern| rust_err_pattern(parsed, pattern));
    matches_err.then(|| {
        "match arm for 'Err(_)' has an empty body, which hides the failure; handle the error or let it propagate"
            .to_string()
    })
}

pub(super) fn rust_if_message(parsed: &ParsedFile, node: Node<'_>) -> Option<String> {
    let condition = node
        .child_by_field_name("condition")
        .filter(|condition| condition.kind() == "let_condition")?;
    if !node.child_by_field_name("consequence").is_some_and(rust_empty_block) {
        return None;
    }
    let matches_err = condition
        .child_by_field_name("pattern")
        .is_some_and(|pattern| rust_err_pattern(parsed, pattern));
    matches_err.then(|| {
        "if let Err(_) has an empty consequence, which hides the failure; handle the error or let it propagate"
            .to_string()
    })
}
