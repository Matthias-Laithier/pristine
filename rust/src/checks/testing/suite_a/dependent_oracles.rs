use super::in_test_context;
use super::script_scopes::has_script_test_suffix;
use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::python_tests::is_python_test_module;
use crate::syntax::{Language, ParsedFile, line_of, named_children};
use tree_sitter::Node;
mod assertions;
mod raising;
mod script;
#[cfg(test)]
mod tests;
use assertions::FIX;
pub const PAIR_SIZE: usize = 2;
pub const CHECK_ID: &str = "TEST-4";
pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "Tautological Assertions",
    summary: "Python test functions asserting == between two identical literals, or is between two identical names or singletons (True, False, None, ...). Assertions inside pytest.raises blocks, or assertRaises blocks of unittest TestCase \
classes, are exempt. JS/TS/TSX .test/.spec callbacks check Jest/Vitest expect.toBe/toEqual and node:assert equal/strictEqual with identical literals or the same identifier; repeated effectful expressions are not reported.",
    languages: CheckLanguages::All,
    run: check_dependent_oracles,
};
pub fn check_dependent_oracles(parsed: &ParsedFile) -> Vec<Finding> {
    let Some(assertions) = language_assertions(parsed) else {
        return Vec::new();
    };
    assertions
        .into_iter()
        .map(|(node, problem)| {
            Finding::code(
                parsed.path.clone(),
                line_of(node),
                CHECK_ID,
                Severity::Error,
                format!("{problem}, so it cannot fail; {FIX}"),
            )
        })
        .collect()
}
fn has_script_marker(parsed: &ParsedFile) -> bool {
    ["toBe", "toEqual", "equal", "strictEqual"]
        .iter()
        .any(|marker| parsed.text.contains(marker))
}
fn language_assertions(parsed: &ParsedFile) -> Option<Vec<(Node<'_>, String)>> {
    match parsed.language {
        Language::Rust => Some(rust_dependent_assertions(parsed)),
        Language::Python => {
            if !parsed.text.contains("assert") || !parsed.is_test || !is_python_test_module(parsed) {
                return None;
            }
            Some(raising::dependent_assertions(parsed))
        }
        language if language.is_script() => {
            if !has_script_test_suffix(parsed.pure_path()) || !parsed.is_test {
                return None;
            }
            if !has_script_marker(parsed) {
                return None;
            }
            Some(script::typescript_dependent_assertions(parsed))
        }
        _ => None,
    }
}
fn rust_dependent_assertions(parsed: &ParsedFile) -> Vec<(Node<'_>, String)> {
    if (!parsed.is_test && !parsed.text.contains("test")) || !parsed.text.contains("assert") {
        return Vec::new();
    }
    parsed
        .nodes_of(&["macro_invocation"])
        .into_iter()
        .filter(|node| in_test_context(parsed, *node))
        .filter_map(|node| rust_tautology(parsed, node).map(|reason| (node, reason)))
        .collect()
}
fn macro_arguments<'a>(parsed: &'a ParsedFile, invocation: Node<'_>) -> Option<Vec<&'a str>> {
    let tree = named_children(invocation)
        .into_iter()
        .find(|node| node.kind() == "token_tree")?;
    let mut start = tree.start_byte() + 1;
    let mut arguments = Vec::new();
    let mut cursor = tree.walk();
    for child in tree.children(&mut cursor) {
        if child.kind() == "," {
            arguments.push(parsed.text.get(start..child.start_byte())?.trim());
            start = child.end_byte();
        }
    }
    arguments.push(parsed.text.get(start..tree.end_byte().checked_sub(1)?)?.trim());
    Some(arguments)
}
fn rust_tautology(parsed: &ParsedFile, invocation: Node<'_>) -> Option<String> {
    let macro_name = parsed.text_of(invocation.child_by_field_name("macro"))?;
    let name = macro_name.rsplit("::").next().unwrap_or(macro_name);
    let arguments = macro_arguments(parsed, invocation)?;
    if name == "assert" && arguments.first() == Some(&"true") {
        return Some("assertion condition is always truthy literal 'true'".to_string());
    }
    if name != "assert_eq"
        || arguments.len() < PAIR_SIZE
        || !matches!((arguments.first(), arguments.get(1)), (Some(left), Some(right)) if !left.is_empty() && left == right)
    {
        return None;
    }
    Some(format!(
        "both sides of the assertion are the same expression '{}'",
        arguments[0]
    ))
}
