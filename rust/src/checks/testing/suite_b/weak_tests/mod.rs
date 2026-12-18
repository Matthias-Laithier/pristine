use tree_sitter::Node;

use crate::checks::testing::suite_b::rust_attributes::{has_attribute, test_functions};
use crate::reports::findings::Finding;
use crate::syntax::{Language, ParsedFile, named_children};

use self::common::{PY_EMPTY_FIX, Weakness, fast_callee, finding};

mod common;
mod python;
mod python_evidence;
mod python_scope;
mod script;
mod script_evidence;
#[cfg(test)]
mod tests;

fn returns_result(parsed: &ParsedFile, function: Node<'_>) -> bool {
    function.child_by_field_name("return_type").is_some_and(|return_type| {
        return_type.kind() == "generic_type"
            && return_type
                .child_by_field_name("type")
                .is_some_and(|base| parsed.node_text(base).rsplit("::").next() == Some("Result"))
    })
}

fn assertion_macro(name: &str) -> bool {
    matches!(
        name.rsplit("::").next().unwrap_or(name),
        "assert"
            | "assert_eq"
            | "assert_ne"
            | "debug_assert"
            | "debug_assert_eq"
            | "debug_assert_ne"
            | "matches"
            | "panic"
            | "unreachable"
    )
}

fn call_is_assertion(parsed: &ParsedFile, call: Node<'_>) -> bool {
    let callee = fast_callee(parsed, call);
    let name = callee.rsplit(['.', ':']).next().unwrap_or(&callee);
    name == "unwrap"
        || ["assert", "check", "verify", "expect"]
            .into_iter()
            .any(|marker| name.contains(marker))
}

fn node_is_assertion(parsed: &ParsedFile, node: Node<'_>) -> bool {
    match node.kind() {
        "macro_invocation" => parsed
            .text_of(node.child_by_field_name("macro"))
            .is_some_and(assertion_macro),
        "call_expression" => call_is_assertion(parsed, node),
        _ => false,
    }
}

fn has_assertion(parsed: &ParsedFile, function: Node<'_>) -> bool {
    let Some(body) = function.child_by_field_name("body") else {
        return false;
    };
    let mut pending = vec![body];
    while let Some(node) = pending.pop() {
        if node_is_assertion(parsed, node) {
            return true;
        }
        pending.extend(named_children(node));
    }
    false
}

fn rust_weak_tests(parsed: &ParsedFile) -> Vec<Finding> {
    if !parsed.is_test && !parsed.text.contains("test") {
        return Vec::new();
    }
    test_functions(parsed)
        .into_iter()
        .filter(|function| {
            !has_attribute(parsed, *function, &["should_panic"])
                && !returns_result(parsed, *function)
                && !has_assertion(parsed, *function)
        })
        .map(|function| {
            let name = parsed.text_of(function.child_by_field_name("name")).unwrap_or("");
            let weakness = Weakness::Empty;
            finding(
                parsed,
                function,
                weakness.severity(),
                weakness.message(Some(name), PY_EMPTY_FIX),
            )
        })
        .collect()
}

pub(super) fn run(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.language == Language::Rust {
        return rust_weak_tests(parsed);
    }
    if !parsed.is_test {
        return Vec::new();
    }
    match parsed.language {
        Language::Python => python::weak_tests(parsed),
        language if language.is_script() => script::weak_tests(parsed),
        _ => Vec::new(),
    }
}
