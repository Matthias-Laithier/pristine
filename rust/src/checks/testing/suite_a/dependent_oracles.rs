//! TEST-4: tautological assertions.
//!
//! Port of `pristine/checks/testing/dependent_oracles/check.py`; the JS/TS
//! matcher analysis lives in [`super::oracles_script`].

use rustc_hash::FxHashMap;
use tree_sitter::Node;

use super::oracles_script::typescript_dependent_assertions;
use super::script_scopes::{has_script_test_suffix, nodes_in_spans};
use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::clients::syntax::{import_bindings, qualified_callee};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::calls::callee_of;
use crate::syntax::parsing::subtree_nodes;
use crate::syntax::python_scopes::ancestors;
use crate::syntax::python_tests::{is_python_test_module, is_test_definition};
use crate::syntax::{Language, ParsedFile, line_of, named_children};

const CHECK_ID: &str = "TEST-4";
const PAIR_SIZE: usize = 2;
const RAISING_METHODS: &[&str] = &["self.assertRaises", "self.assertRaisesRegex"];
const TEST_CASE_CLASSES: &[&str] = &["unittest.TestCase", "unittest.IsolatedAsyncioTestCase"];
const IDENTITY_KINDS: &[&str] = &["true", "false", "none", "ellipsis", "identifier"];
const LITERAL_KINDS: &[&str] = &[
    "true",
    "false",
    "none",
    "ellipsis",
    "integer",
    "float",
    "unary_operator",
    "concatenated_string",
    "string",
    "string_start",
    "string_content",
    "string_end",
    "escape_sequence",
    "tuple",
    "list",
    "set",
    "dictionary",
    "pair",
    "parenthesized_expression",
];
const WRAPPER_KINDS: &[&str] = &["expression_statement", "parenthesized_expression"];
const FIX: &str = "compare against a hand-checked value or an independent invariant derived from the contract — do NOT use dummy assertions like assert True";

fn normalized(parsed: &ParsedFile, node: Node<'_>) -> String {
    parsed.node_text(node).split_whitespace().collect::<Vec<_>>().join(" ")
}

fn unwrapped(node: Node<'_>) -> Node<'_> {
    let mut current = node;
    while WRAPPER_KINDS.contains(&current.kind()) && current.named_child_count() == 1 {
        current = current.named_child(0).expect("single named child");
    }
    current
}

fn always_truthy_assert(parsed: &ParsedFile, node: Node<'_>) -> Option<String> {
    if node.kind() != "assert_statement" || node.named_child_count() == 0 {
        return None;
    }
    let condition = unwrapped(node.named_child(0)?);
    if matches!(condition.kind(), "true" | "ellipsis") {
        return Some(format!(
            "assertion condition is always truthy literal '{}'",
            normalized(parsed, condition)
        ));
    }
    if condition.kind() == "integer" {
        let text = normalized(parsed, condition);
        let stripped = text.trim_start_matches(['+', '-']);
        if !matches!(stripped, "0" | "0x0" | "0b0" | "0o0") {
            return Some(format!("assertion condition is always truthy literal '{text}'"));
        }
    }
    if condition.kind() == "call"
        && callee_of(&parsed.text, condition) == "isinstance"
        && let Some(arguments) = condition.child_by_field_name("arguments")
        && arguments.named_child_count() == PAIR_SIZE
        && arguments
            .named_child(1)
            .is_some_and(|second| normalized(parsed, second) == "object")
    {
        return Some("isinstance(..., object) is always true".to_string());
    }
    None
}

fn compared_pair<'a>(parsed: &ParsedFile, node: Node<'a>) -> Option<(Node<'a>, Node<'a>, &'a str)> {
    let (operands, operator) = if node.kind() == "assert_statement" && node.named_child_count() > 0 {
        let condition = unwrapped(node.named_child(0)?);
        if condition.kind() != "comparison_operator" {
            (Vec::new(), None)
        } else {
            let mut cursor = condition.walk();
            let operators: Vec<&str> = condition
                .children(&mut cursor)
                .filter(|child| !child.is_named())
                .map(|child| child.kind())
                .collect();
            if operators.len() == 1 {
                (named_children(condition), Some(operators[0]))
            } else {
                (Vec::new(), None)
            }
        }
    } else if node.kind() == "call" {
        let operator = match callee_of(&parsed.text, node).as_ref() {
            "self.assertEqual" => Some("=="),
            "self.assertIs" => Some("is"),
            _ => None,
        };
        let operator = operator?;
        let operands = node
            .child_by_field_name("arguments")
            .map_or_else(Vec::new, |arguments| {
                named_children(arguments).into_iter().take(PAIR_SIZE).collect()
            });
        (operands, Some(operator))
    } else {
        return None;
    };
    let operator = operator.filter(|operator| matches!(*operator, "==" | "is"))?;
    if operands.len() != PAIR_SIZE {
        return None;
    }
    Some((unwrapped(operands[0]), unwrapped(operands[1]), operator))
}

fn cannot_differ(side: Node<'_>, operator: &str) -> bool {
    if operator == "is" {
        IDENTITY_KINDS.contains(&side.kind())
    } else {
        subtree_nodes(side)
            .into_iter()
            .all(|node| LITERAL_KINDS.contains(&node.kind()))
    }
}

fn tautology_reason(parsed: &ParsedFile, node: Node<'_>) -> Option<String> {
    if let Some(reason) = always_truthy_assert(parsed, node) {
        return Some(reason);
    }
    let (left, right, operator) = compared_pair(parsed, node)?;
    let left_text = normalized(parsed, left);
    if left_text != normalized(parsed, right) || !cannot_differ(left, operator) {
        return None;
    }
    Some(format!(
        "both sides of the assertion are the same expression '{left_text}'"
    ))
}

struct RaisingContexts<'a> {
    bindings: FxHashMap<String, String>,
    classes: FxHashMap<String, Node<'a>>,
}

impl<'a> RaisingContexts<'a> {
    fn new(parsed: &'a ParsedFile) -> Self {
        let classes = parsed
            .nodes_of(&["class_definition"])
            .into_iter()
            .filter_map(|node| {
                let name = node.child_by_field_name("name")?;
                Some((parsed.node_text(name).to_string(), node))
            })
            .collect();
        Self {
            bindings: import_bindings(parsed),
            classes,
        }
    }

    fn is_test_case(&self, parsed: &ParsedFile, definition: Node<'_>, depth: usize) -> bool {
        if depth > 32 {
            return false;
        }
        let Some(superclasses) = definition.child_by_field_name("superclasses") else {
            return false;
        };
        for base in named_children(superclasses) {
            let name = normalized(parsed, base);
            if qualified_callee(&name, &self.bindings)
                .is_some_and(|qualified| TEST_CASE_CLASSES.contains(&qualified.as_str()))
            {
                return true;
            }
            if let Some(local) = self.classes.get(&name)
                && local.id() != definition.id()
                && self.is_test_case(parsed, *local, depth + 1)
            {
                return true;
            }
        }
        false
    }

    fn raises(&self, parsed: &ParsedFile, call: Node<'_>) -> bool {
        let callee = callee_of(&parsed.text, call);
        if qualified_callee(&callee, &self.bindings).as_deref() == Some("pytest.raises") {
            return true;
        }
        if !RAISING_METHODS.contains(&callee.as_ref()) {
            return false;
        }
        ancestors(call)
            .into_iter()
            .find(|holder| holder.kind() == "class_definition")
            .is_some_and(|definition| self.is_test_case(parsed, definition, 0))
    }

    fn opens(&self, parsed: &ParsedFile, statement: Node<'_>) -> bool {
        let Some(first) = named_children(statement).first().copied() else {
            return false;
        };
        subtree_nodes(first).into_iter().any(|item| {
            item.kind() == "with_item"
                && item
                    .child_by_field_name("value")
                    .filter(|value| value.kind() == "call")
                    .is_some_and(|value| self.raises(parsed, value))
        })
    }

    fn encloses(&self, parsed: &ParsedFile, node: Node<'_>) -> bool {
        for holder in ancestors(node) {
            if is_test_definition(&parsed.text, holder) {
                return false;
            }
            if holder.kind() == "with_statement" && self.opens(parsed, holder) {
                return true;
            }
        }
        false
    }
}

fn dependent_assertions(parsed: &ParsedFile) -> Vec<(Node<'_>, String)> {
    if !parsed.text.contains("assert") {
        return Vec::new();
    }
    let tests: Vec<Node<'_>> = parsed
        .nodes_of(&["function_definition"])
        .into_iter()
        .filter(|node| is_test_definition(&parsed.text, *node))
        .collect();
    if tests.is_empty() {
        return Vec::new();
    }
    let raw = if parsed.text.contains("assertEqual") || parsed.text.contains("assertIs") {
        parsed.nodes_of(&["assert_statement", "call"])
    } else {
        parsed.nodes_of(&["assert_statement"])
    };
    let mut contexts: Option<RaisingContexts<'_>> = None;
    let mut found = Vec::new();
    for node in nodes_in_spans(&raw, &tests) {
        let Some(reason) = tautology_reason(parsed, node) else {
            continue;
        };
        let contexts = contexts.get_or_insert_with(|| RaisingContexts::new(parsed));
        if !contexts.encloses(parsed, node) {
            found.push((node, reason));
        }
    }
    found
}

pub fn check_dependent_oracles(parsed: &ParsedFile) -> Vec<Finding> {
    let assertions = match parsed.language {
        Language::Python => {
            if !parsed.text.contains("assert") || !parsed.is_test || !is_python_test_module(parsed) {
                return Vec::new();
            }
            dependent_assertions(parsed)
        }
        language if language.is_script() => {
            if !has_script_test_suffix(parsed.pure_path()) || !parsed.is_test {
                return Vec::new();
            }
            if !["toBe", "toEqual", "equal", "strictEqual"]
                .iter()
                .any(|marker| parsed.text.contains(marker))
            {
                return Vec::new();
            }
            typescript_dependent_assertions(parsed)
        }
        _ => return Vec::new(),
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

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "Tautological Assertions",
    summary: "Python test functions asserting == between two identical literals, or is between two identical names or singletons (True, False, None, ...). Assertions inside pytest.raises blocks, or assertRaises blocks of unittest TestCase classes, are exempt. JS/TS/TSX .test/.spec callbacks check Jest/Vitest expect.toBe/toEqual and node:assert equal/strictEqual with identical literals or the same identifier; repeated effectful expressions are not reported.",
    languages: CheckLanguages::All,
    run: check_dependent_oracles,
};

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    const REPORTED: &str = "import pytest\n\n\nclass TestInvoice:\n    def test_invoice_total_matches(self):\n        self.assertEqual(4200, 4200)\n\n\ndef test_order_total_sums_line_totals(order):\n    assert order is order\n    assert True is True\n    assert (\"EUR\", [1, -2.5]) == (\"EUR\", [1,  -2.5])\n    assert {\"currency\": \"EUR\"} == {\"currency\": \"EUR\"}\n    self.assertIs(None, None)\n";

    const EXEMPT: &str = "import pytest\n\n\ndef make_order():\n    return Order(lines=[])\n\n\ndef test_order_total_is_reported(order, queue, other):\n    assert order.total == order.total\n    assert order == order\n    assert order.lines is order.lines\n    assert order.lines[0] is order.lines[0]\n    assert [] is []\n    assert f\"{order}\" == f\"{order}\"\n    assert order.total != order.total\n    assert order.total is not order.total\n    assert order.total == other.total\n    assert order.total == order.total == order.total\n    assert calculate_order_total_in_cents(order) == calculate_order_total_in_cents(order)\n    assert load_store() is load_store()\n    with pytest.raises(TypeError):\n        assert True is True\n    expected = calculate_order_total_in_cents(order)\n    assert calculate_order_total_in_cents(order) == expected\n    expected = calculate_order_total_in_cents(order)\n    order.add_line(Line(unit_price_in_cents=100, quantity=1))\n    assert calculate_order_total_in_cents(order) == expected\n    expected = make_order()\n    assert make_order() == expected\n    expected = Money(4200)\n    assert Money(4200) == expected\n    expected = next(queue)\n    assert next(queue) == expected\n    service = runtime.data_qa()\n    assert runtime.data_qa() is service\n    expected = await pricing.total(order)\n    assert await pricing.total(order) == expected\n    assert decode(encode(order)) == order\n    self.assertEqual(order.total, 4200)\n";

    const RAISING: &str = "import unittest\nfrom pytest import raises as fails\n\n\nclass InvoiceCase(unittest.TestCase):\n    pass\n\n\nclass TestInvoice(InvoiceCase):\n    def test_rejects_negative_totals(self):\n        with self.assertRaises(ValueError):\n            assert True is True\n        with self.assertRaisesRegex(ValueError, \"negative\"):\n            assert None is None\n\n\nclass TestOrder:\n    def test_rejects_empty_orders(self):\n        with self.assertRaises(ValueError):\n            assert True is True\n\n\ndef test_rejects_unknown_currency(validator):\n    with fails(ValueError):\n        assert False is False\n    with validator.raises(ValueError):\n        assert False is False\n";

    fn parse(path: &str, language: Language, source: &str) -> ParsedFile {
        ParsedFile::parse(
            path.to_string(),
            language,
            source.to_string(),
            crate::files::path_roles::is_test_path(Path::new(path)),
        )
        .expect("parse fixture")
    }

    fn python(path: &str, source: &str) -> Vec<Finding> {
        check_dependent_oracles(&parse(path, Language::Python, source))
    }

    fn lines(findings: &[Finding]) -> Vec<usize> {
        findings.iter().map(|finding| finding.line).collect()
    }

    #[test]
    fn reports_assertions_that_cannot_fail() {
        let found = python("tests/test_orders.py", REPORTED);
        assert_eq!(lines(&found), [6, 10, 11, 12, 13, 14]);
        assert!(found.iter().all(|finding| finding.severity == Severity::Error));
        assert_eq!(
            found[1].message,
            "both sides of the assertion are the same expression 'order', so it cannot fail; compare against a hand-checked value or an independent invariant derived from the contract — do NOT use dummy assertions like assert True"
        );
    }

    #[test]
    fn reports_always_truthy_assertion_conditions() {
        let source = "def test_flags(value):\n    assert True\n    assert 42\n    assert isinstance(value, object)\n    assert 0\n    assert isinstance(value, str)\n";
        let found = python("tests/test_flags.py", source);
        assert_eq!(lines(&found), [2, 3, 4]);
        assert_eq!(
            found[0].message,
            "assertion condition is always truthy literal 'True', so it cannot fail; compare against a hand-checked value or an independent invariant derived from the contract — do NOT use dummy assertions like assert True"
        );
    }

    #[test]
    fn keeps_assertions_that_can_fail() {
        assert!(python("tests/test_orders.py", EXEMPT).is_empty());
        assert!(python("orders/pricing.py", REPORTED).is_empty());
    }

    #[test]
    fn only_resolved_raising_contexts_exempt_assertions() {
        assert_eq!(lines(&python("tests/test_invoice.py", RAISING)), [20, 27]);
    }

    #[test]
    fn reports_typescript_literal_and_identity_oracles() {
        let source = "import {test as check, expect as verify} from \"vitest\";\nimport assert from \"node:assert/strict\";\nimport {equal as compare} from \"node:assert\";\ncheck(\"oracle\", () => {\n  verify(42).toBe(42);\n  verify(value).toEqual(value);\n  verify([1, -2]).toEqual([1,-2]);\n  assert.strictEqual(value, value);\n  compare(\"EUR\", \"EUR\");\n  verify(load()).toBe(load());\n  verify(service.value).toBe(service.value);\n  verify([]).toBe([]);\n  assert.equal({}, {});\n  verify(-1).toBe(+1);\n  verify(\"a b\").toBe(\"ab\");\n  verify(value).not.toBe(value);\n  verify(1).toBe(2);\n});\n";
        for extension in ["test.ts", "spec.tsx"] {
            let found = check_dependent_oracles(&parse(
                &format!("tests/orders.{extension}"),
                if extension.ends_with("tsx") {
                    Language::Tsx
                } else {
                    Language::TypeScript
                },
                source,
            ));
            assert_eq!(lines(&found), [5, 6, 7, 8, 9], "{extension}");
        }
    }

    #[test]
    fn typescript_oracles_require_owned_assertion_and_callback() {
        let source = "import {test, expect} from \"vitest\";\nimport assert from \"node:assert\";\nexpect(1).toBe(1);\ntest(\"shadow\", (expect, assert) => { expect(1).toBe(1); assert.equal(1, 1); });\nfunction helper(test) { test(\"custom\", () => expect(1).toBe(1)); }\ntest(\"local\", () => { const expect = custom; expect(1).toBe(1); });\n";
        assert!(check_dependent_oracles(&parse("tests/orders.test.ts", Language::TypeScript, source)).is_empty());
        assert!(
            check_dependent_oracles(&parse(
                "orders.ts",
                Language::TypeScript,
                "test(\"x\", () => expect(1).toBe(1));"
            ))
            .is_empty()
        );
    }

    #[test]
    fn jest_namespace_aliases_and_function_callbacks() {
        let source = "import * as framework from \"@jest/globals\";\nimport {strictEqual as compare} from \"node:assert\";\nframework.it.only(\"oracle\", function () {\n  framework.expect(1).toBe(1);\n  compare(value, value);\n});\n";
        let found = check_dependent_oracles(&parse("tests/orders.test.tsx", Language::Tsx, source));
        assert_eq!(lines(&found), [4, 5]);
    }
}
