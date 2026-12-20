use super::*;
use crate::checks::testing::suite_a::{lines, parse};
const REPORTED: &str = "import pytest\n\n\nclass TestInvoice:\n    def test_invoice_total_matches(self):\n        self.assertEqual(4200, 4200)\n\n\ndef test_order_total_sums_line_totals(order):\n    assert order \
is order\n    assert True is True\n    assert (\"EUR\", [1, -2.5]) == (\"EUR\", [1,  -2.5])\n    assert {\"currency\": \"EUR\"} == {\"currency\": \"EUR\"}\n    self.assertIs(None, None)\n";
const EXEMPT: &str = "import pytest\n\n\ndef make_order():\n    return Order(lines=[])\n\n\ndef test_order_total_is_reported(order, queue, other):\n    assert order.total == order.total\n    assert order == order\n    assert order.lines is order.lines\n    assert order.lines[0] is order.lines[0]\n    assert [] is []\n    assert f\"{order}\" == f\"{order}\"\n    assert order.total != order.total\n    assert order.total is not order.total\n    assert order.total == other.total\n    assert order.total == order.total == order.total\n    assert calculate_order_total_in_cents(order) == calculate_order_total_in_cents(order)\n    assert load_store() is load_store()\n    with pytest.raises(TypeError):\n        assert True is True\n    expected = \
calculate_order_total_in_cents(order)\n    assert calculate_order_total_in_cents(order) == expected\n    expected = calculate_order_total_in_cents(order)\n    order.add_line(Line(unit_price_in_cents=100, quantity=1))\n    assert calculate_order_total_in_cents(order) == expected\n    expected = make_order()\n    assert make_order() == expected\n    expected = Money(4200)\n    assert Money(4200) == expected\n    expected = next(queue)\n    assert next(queue) == expected\n    service = runtime.data_qa()\n    assert runtime.data_qa() is service\n    expected = await pricing.total(order)\n    assert await pricing.total(order) == expected\n    assert decode(encode(order)) == order\n    self.assertEqual(order.total, 4200)\n";
const RAISING: &str = "import unittest\nfrom pytest import raises as fails\n\n\nclass InvoiceCase(unittest.TestCase):\n    pass\n\n\nclass TestInvoice(InvoiceCase):\n    def test_rejects_negative_totals(self):\n        with self.assertRaises(ValueError):\n            assert True is True\n        with self.assertRaisesRegex(ValueError, \"negative\"):\n            \
assert None is None\n\n\nclass TestOrder:\n    def test_rejects_empty_orders(self):\n        with self.assertRaises(ValueError):\n            assert True is True\n\n\ndef test_rejects_unknown_currency(validator):\n    with fails(ValueError):\n        assert False is False\n    with validator.raises(ValueError):\n        assert False is False\n";
const MATCHER_ORACLES: &str = "import {test as check, expect as verify} from \"vitest\";\nimport assert from \"node:assert/strict\";\nimport {equal as compare} from \"node:assert\";\ncheck(\"oracle\", () => {\n  verify(42).toBe(42);\n  verify(value).toEqual(value);\n  verify([1, -2]).toEqual([1,-2]);\n  assert.strictEqual(value, \
value);\n  compare(\"EUR\", \"EUR\");\n  verify(load()).toBe(load());\n  verify(service.value).toBe(service.value);\n  verify([]).toBe([]);\n  assert.equal({}, {});\n  verify(-1).toBe(+1);\n  verify(\"a b\").toBe(\"ab\");\n  verify(value).not.toBe(value);\n  verify(1).toBe(2);\n});\n";
const RUST_TAUTOLOGIES: &str = concat!(
    "#[test]\n",
    "fn direct() { assert!(true); }\n",
    "fn production() { assert!(true); debug_assert!(true); debug_assert_eq!(value, value); }\n",
    "#[cfg(test)]\n",
    "mod tests {\n",
    "    #[test]\n",
    "    fn tautologies() {\n",
    "        assert!(true);\n",
    "        debug_assert!(true);\n",
    "        std::debug_assert!(true, \"msg\");\n",
    "        assert!(false);\n",
    "        debug_assert!(false);\n",
    "        assert_eq!(value, value);\n",
    "        debug_assert_eq!(value, value);\n",
    "        std::debug_assert_eq!(value + 1, value + 1, \"msg\");\n",
    "        assert_eq!(value + 1, value + 1);\n",
    "        assert_ne!(value, value);\n",
    "        debug_assert_ne!(value, value);\n",
    "        assert_eq!(value, other);\n",
    "        debug_assert_eq!(value, other);\n",
    "        assert_eq!((1, 2), (1, 2), \"message\");\n",
    "    }\n",
    "}\n",
    "#[cfg(all(test, feature = \"extra\"))]\n",
    "mod gated {\n",
    "    fn helper() { debug_assert!(true); }\n",
    "}\n",
);
fn python(path: &str, source: &str) -> Vec<Finding> {
    check_dependent_oracles(&parse(path, Language::Python, source))
}
fn rust(path: &str, source: &str) -> Vec<Finding> {
    check_dependent_oracles(&parse(path, Language::Rust, source))
}
fn typescript(path: &str, source: &str) -> Vec<Finding> {
    check_dependent_oracles(&parse(path, Language::TypeScript, source))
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
fn reports_rust_tautologies_only_in_test_contexts() {
    let found = rust("src/lib.rs", RUST_TAUTOLOGIES);
    assert_eq!(lines(&found), [2, 8, 9, 10, 13, 14, 15, 16, 21, 26]);
    assert!(found.iter().all(|finding| finding.severity == Severity::Error));
}
#[test]
fn rust_standalone_test_files_include_helper_assertions() {
    let source = "fn helper() {\n    assert!(true);\n}\n";
    assert_eq!(lines(&rust("tests/oracles.rs", source)), [2]);
    assert_eq!(lines(&rust("src/oracles_test.rs", source)), [2]);
    assert!(rust("src/oracles.rs", source).is_empty());
}
#[test]
fn reports_typescript_literal_and_identity_oracles() {
    for (extension, language) in [("test.ts", Language::TypeScript), ("spec.tsx", Language::Tsx)] {
        let parsed = parse(&format!("tests/orders.{extension}"), language, MATCHER_ORACLES);
        assert_eq!(lines(&check_dependent_oracles(&parsed)), [5, 6, 7, 8, 9], "{extension}");
    }
}
#[test]
fn typescript_oracles_require_owned_assertion_and_callback() {
    let source = "import {test, expect} from \"vitest\";\nimport assert from \"node:assert\";\nexpect(1).toBe(1);\ntest(\"shadow\", (expect, assert) => { expect(1).toBe(1); \
assert.equal(1, 1); });\nfunction helper(test) { test(\"custom\", () => expect(1).toBe(1)); }\ntest(\"local\", () => { const expect = custom; expect(1).toBe(1); });\n";
    assert!(typescript("tests/orders.test.ts", source).is_empty());
    assert!(typescript("orders.ts", "test(\"x\", () => expect(1).toBe(1));").is_empty());
}
#[test]
fn jest_namespace_aliases_and_function_callbacks() {
    let source = "import * as framework from \"@jest/globals\";\nimport {strictEqual as compare} from \"node:assert\";\nframework.it.only(\"oracle\", function () {\n  framework.expect(1).toBe(1);\n  compare(value, value);\n});\n";
    let found = check_dependent_oracles(&parse("tests/orders.test.tsx", Language::Tsx, source));
    assert_eq!(lines(&found), [4, 5]);
}
