use std::collections::HashMap;

use tree_sitter::Node;

use crate::reports::findings::{Finding, Severity};
use crate::syntax::calls::callee_of;
use crate::syntax::named_children;
use crate::syntax::python_calls::qualified_callee;
use crate::syntax::{ParsedFile, line_of};

const CHECK_ID: &str = "TEST-6";
const PYTHON_XFAIL: &str = "pytest.mark.xfail";
pub(super) const SKIP_FIX: &str = "fix the test or remove it instead of skipping it silently";
const XFAIL_FIX: &str = "pass strict=True so an unexpected pass fails instead of acting as a silent skip";
const PYTHON_MARK_SKIP: &[&str] = &["pytest.mark.skip", "unittest.skip"];
const PYTHON_SKIP_CALLS: &[&str] = &["pytest.skip", "self.skipTest"];

fn unwrap_parenthesized<'tree>(mut node: Option<Node<'tree>>) -> Option<Node<'tree>> {
    while let Some(current) = node {
        if current.kind() != "parenthesized_expression" || current.named_child_count() != 1 {
            return Some(current);
        }
        node = current.named_child(0);
    }
    node
}

fn comparison_is_same(parsed: &ParsedFile, node: Node<'_>, expected: bool) -> bool {
    if node.kind() != "comparison_operator" || node.named_child_count() != 2 {
        return false;
    }
    let mut cursor = node.walk();
    let mut operators = node
        .children(&mut cursor)
        .filter(|child| !child.is_named())
        .map(|child| child.kind());
    let wanted = match expected {
        true => "==",
        false => "!=",
    };
    let same = parsed.text_of(node.named_child(0)) == parsed.text_of(node.named_child(1));
    operators.next() == Some(wanted) && operators.next().is_none() && same
}

pub(super) fn is_python_const_bool(parsed: &ParsedFile, node: Option<Node<'_>>, expected: bool) -> bool {
    let Some(node) = unwrap_parenthesized(node) else {
        return false;
    };
    if node.kind() == if expected { "true" } else { "false" } {
        return true;
    }
    comparison_is_same(parsed, node, expected)
}

pub(super) fn is_script_const_bool(parsed: &ParsedFile, node: Option<Node<'_>>, expected: bool) -> bool {
    let Some(node) = unwrap_parenthesized(node) else {
        return false;
    };
    if node.kind() == if expected { "true" } else { "false" } {
        return true;
    }
    if node.kind() != "binary_expression" {
        return false;
    }
    let operator = parsed.text_of(node.child_by_field_name("operator")).unwrap_or("");
    let same = parsed.text_of(node.child_by_field_name("left")).unwrap_or("")
        == parsed.text_of(node.child_by_field_name("right")).unwrap_or("");
    if expected {
        matches!(operator, "===" | "==") && same
    } else {
        matches!(operator, "!==" | "!=") && same
    }
}

fn keyword_bool(parsed: &ParsedFile, arguments: Option<Node<'_>>, name: &str, expected: bool) -> bool {
    arguments.is_some_and(|arguments| {
        named_children(arguments).into_iter().any(|argument| {
            argument.kind() == "keyword_argument"
                && parsed.text_of(argument.child_by_field_name("name")) == Some(name)
                && is_python_const_bool(parsed, argument.child_by_field_name("value"), expected)
        })
    })
}

pub(super) fn first_argument(arguments: Option<Node<'_>>) -> Option<Node<'_>> {
    arguments.and_then(|arguments| arguments.named_child(0))
}

fn call_mark_name(parsed: &ParsedFile, node: Node<'_>, bindings: &HashMap<String, String>) -> Option<String> {
    let raw = callee_of(&parsed.text, node);
    let qualified = qualified_callee(&raw, bindings);
    let name = qualified.as_deref().unwrap_or(&raw);
    let arguments = node.child_by_field_name("arguments");
    let first = first_argument(arguments);
    let marked = match name {
        "pytest.mark.skip" | "unittest.skip" => true,
        PYTHON_XFAIL => !keyword_bool(parsed, arguments, "strict", true),
        "pytest.mark.skipif" | "unittest.skipIf" => {
            is_python_const_bool(parsed, first, true) || keyword_bool(parsed, arguments, "condition", true)
        }
        "unittest.skipUnless" => {
            is_python_const_bool(parsed, first, false) || keyword_bool(parsed, arguments, "condition", false)
        }
        _ => false,
    };
    marked.then(|| name.to_string())
}

fn bare_mark_name(parsed: &ParsedFile, node: Node<'_>, bindings: &HashMap<String, String>) -> Option<String> {
    let nested = node.parent().is_some_and(|parent| {
        parent.kind() == "attribute"
            || (parent.kind() == "call" && parent.child_by_field_name("function") == Some(node))
    });
    if !matches!(node.kind(), "attribute" | "identifier") || nested {
        return None;
    }
    let raw = parsed.node_text(node);
    let qualified = qualified_callee(raw, bindings);
    let name = qualified.as_deref().unwrap_or(raw);
    (PYTHON_MARK_SKIP.contains(&name) || name == PYTHON_XFAIL).then(|| name.to_string())
}

pub(super) fn mark_skip_name(
    parsed: &ParsedFile,
    node: Node<'_>,
    bindings: &HashMap<String, String>,
) -> Option<String> {
    match node.kind() {
        "call" => call_mark_name(parsed, node, bindings),
        _ => bare_mark_name(parsed, node, bindings),
    }
}

pub(super) fn is_fixture(parsed: &ParsedFile, decorator: Node<'_>, bindings: &HashMap<String, String>) -> bool {
    let Some(expression) = decorator.named_child(0).filter(|_| decorator.kind() == "decorator") else {
        return false;
    };
    let raw = match expression.kind() == "call" {
        true => callee_of(&parsed.text, expression),
        false => parsed.node_text(expression).into(),
    };
    qualified_callee(&raw, bindings).as_deref().unwrap_or(&raw) == "pytest.fixture"
}

pub(super) fn mark_error(parsed: &ParsedFile, node: Node<'_>, name: &str, module: bool) -> Finding {
    let prefix = if module { "module-level " } else { "" };
    let message = match name == PYTHON_XFAIL {
        true => format!("{prefix}non-strict '{name}'; {XFAIL_FIX}"),
        false if module => format!("module-level pytestmark '{name}'; {SKIP_FIX}"),
        false => format!("unconditional @{name}; {SKIP_FIX}"),
    };
    error(parsed, node, message)
}

pub(super) fn is_skip_call(callee: &str, bindings: &HashMap<String, String>) -> bool {
    let qualified = qualified_callee(callee, bindings);
    PYTHON_SKIP_CALLS.contains(&callee) || qualified.is_some_and(|name| PYTHON_SKIP_CALLS.contains(&name.as_str()))
}

pub(super) fn error(parsed: &ParsedFile, node: Node<'_>, message: impl Into<String>) -> Finding {
    Finding::code(parsed.path.clone(), line_of(node), CHECK_ID, Severity::Error, message)
}
