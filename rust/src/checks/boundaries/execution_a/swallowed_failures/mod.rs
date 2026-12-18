mod python;
mod python_scope;
mod rust_fmt;
mod scripts;
mod verdicts;

#[cfg(test)]
mod rust_tests;

use rustc_hash::FxHashSet;
use tree_sitter::Node;

use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{Language, ParsedFile, line_of, named_children};

const CHECK_ID: &str = "SAFE-4";
const PROPAGATE_HINT: &str = "handle a specific recoverable case, translate it while keeping the cause, or let it propagate — do NOT silence it by logging before returning a fallback or listing broad exception tuples";
const NARROW_HINT: &str = "narrow the catch to the expected error, or let the failure propagate — do NOT silence it by logging and returning a fallback";
const RETURN_KEYWORD: &str = "return ";

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "Swallowed Failures",
    summary: concat!(
        "Handlers that hide a failure: silent Python excepts, empty or empty-returning JS/TS/JSX/TSX catches, ",
        "and empty Rust Err(_) arms/if-let consequences or bare .ok() result drops."
    ),
    languages: CheckLanguages::All,
    run: check_swallowed_failures,
};

pub struct HandlerScope {
    pub logging_callees: FxHashSet<String>,
    pub default_constants: FxHashSet<String>,
}

fn rust_err_pattern(parsed: &ParsedFile, node: Node<'_>) -> bool {
    let pattern = super::common::first_child_if(node, &["match_pattern"]);
    if pattern.kind() != "tuple_struct_pattern" {
        return false;
    }
    let compact = super::common::compact_node(parsed, pattern);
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
    node.kind() == "block"
        && named_children(node)
            .into_iter()
            .all(|child| matches!(child.kind(), "line_comment" | "block_comment" | "doc_comment"))
}

fn rust_match_message(parsed: &ParsedFile, node: Node<'_>) -> Option<String> {
    let matches_err = node
        .child_by_field_name("pattern")
        .is_some_and(|pattern| rust_err_pattern(parsed, pattern));
    let value = node.child_by_field_name("value");
    let empty = value.is_some_and(|value| rust_empty_block(value) || value.kind() == "unit_expression");
    (matches_err && empty).then(|| {
        "match arm for 'Err(_)' has an empty body, which hides the failure; handle the error or let it propagate"
            .to_string()
    })
}

fn rust_if_message(parsed: &ParsedFile, node: Node<'_>) -> Option<String> {
    let matches_err = node.child_by_field_name("condition").is_some_and(|condition| {
        condition.kind() == "let_condition"
            && condition
                .child_by_field_name("pattern")
                .is_some_and(|pattern| rust_err_pattern(parsed, pattern))
    });
    let empty = node.child_by_field_name("consequence").is_some_and(rust_empty_block);
    (matches_err && empty).then(|| {
        "if let Err(_) has an empty consequence, which hides the failure; handle the error or let it propagate"
            .to_string()
    })
}

fn receiver_handles_error(parsed: &ParsedFile, receiver: Option<Node<'_>>) -> bool {
    let Some(call) = receiver.filter(|node| node.kind() == "call_expression") else {
        return false;
    };
    let Some(function) = call
        .child_by_field_name("function")
        .filter(|node| node.kind() == "field_expression")
    else {
        return false;
    };
    super::common::text(parsed, function.child_by_field_name("field")) == "inspect_err"
}

fn rust_ok_drop(parsed: &ParsedFile, statement: Node<'_>) -> Option<String> {
    let call = statement
        .named_child(0)
        .filter(|expression| statement.named_child_count() == 1 && expression.kind() == "call_expression")?;
    let function = call.child_by_field_name("function")?;
    if function.kind() != "field_expression"
        || super::common::text(parsed, function.child_by_field_name("field")) != "ok"
        || receiver_handles_error(parsed, function.child_by_field_name("value"))
        || rust_fmt::is_infallible(parsed, function.child_by_field_name("value"))
    {
        return None;
    }
    if call
        .child_by_field_name("arguments")
        .is_none_or(|arguments| arguments.named_child_count() != 0)
    {
        return None;
    }
    Some(format!(
        "'{}' discards a Result without binding or handling it; handle the error or let it propagate",
        super::common::compact_node(parsed, call)
    ))
}

fn rust_swallows(parsed: &ParsedFile) -> Vec<Finding> {
    parsed
        .nodes_of(&["match_arm", "if_expression", "expression_statement"])
        .into_iter()
        .filter_map(|node| {
            if super::common::rust_test_scope(parsed, node) {
                return None;
            }
            let message = match node.kind() {
                "expression_statement" => rust_ok_drop(parsed, node),
                "match_arm" => rust_match_message(parsed, node),
                "if_expression" => rust_if_message(parsed, node),
                _ => None,
            }?;
            Some(super::common::check_finding!(
                parsed,
                line_of(node),
                Severity::Warning,
                message,
            ))
        })
        .collect()
}

pub fn check_swallowed_failures(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.language == Language::Rust
        && (super::rust_paths::is_cargo_support(parsed) || super::rust_paths::is_build_script(parsed))
    {
        return Vec::new();
    }
    match parsed.language {
        Language::Python => {
            let clauses = parsed.nodes_of(&["except_clause"]);
            python::python_swallows(parsed, &clauses)
        }
        language if language.is_script() => {
            let clauses = parsed.nodes_of(&["catch_clause"]);
            scripts::script_swallows(parsed, &clauses)
        }
        Language::Rust => rust_swallows(parsed),
        _ => Vec::new(),
    }
}
