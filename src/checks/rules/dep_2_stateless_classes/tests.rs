use super::check_stateless_classes;
use crate::checks::composition::oop_and_imports::test_support::{lines, parse};
use crate::reports::findings::Finding;
use crate::syntax::Language;

fn stateless(path: &str, source: &str, language: Language) -> Vec<Finding> {
    check_stateless_classes(&parse(path, source, language))
}

#[test]
fn reports_python_namespace_class() {
    let source = concat!(
        "class PriceMath:\n    \"\"\"Price helpers.\"\"\"\n\n    @staticmethod\n    def line_total(unit_price, quantity):\n        return unit_price * quantity\n\n",
        "    @classmethod\n    def _discounted(cls, total, rate):\n        return total * (1 - rate)\n\n\nTOTAL = PriceMath.line_total(3, 4)\n"
    );
    let found = stateless("names.py", source, Language::Python);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].line, 1);
    assert_eq!(
        found[0].message,
        "class 'PriceMath' only groups functions that need no instance; make them module-level functions"
    );
}

#[test]
fn keeps_python_classes_with_state_or_instances() {
    for source in [
        "class Names(Formatter):\n    @staticmethod\n    def full(given):\n        return given\n",
        "class Names:\n    SEPARATOR = ' '\n\n    @staticmethod\n    def full(given):\n        return given\n",
        "class Names:\n    @staticmethod\n    def full(given):\n        ...\n",
        "class Names:\n    @staticmethod\n    def full(given):\n        return given\n\nNAMES = Names()\n",
        "class Goal:\n    @staticmethod\n    def gte(value):\n        return value\n\n    @staticmethod\n    def lte(value):\n        return value\n",
    ] {
        assert!(stateless("names.py", source, Language::Python).is_empty(), "{source}");
    }
}

#[test]
fn reports_script_static_namespace_with_private_helper() {
    let source = "export class Totals { private static helper() { return 1; } static calculate(order) { return order.total; } }\n";
    let found = stateless("totals.ts", source, Language::TypeScript);
    assert_eq!(lines(&found), [1]);
    let instantiated = format!("{source}new Totals();\n");
    assert!(stateless("totals.ts", &instantiated, Language::TypeScript).is_empty());
}

#[test]
fn pytest_classes_are_exempt_only_in_tests() {
    let source = "class TestNames:\n    @staticmethod\n    def test_full():\n        assert full('a') == 'a'\n";
    assert!(stateless("test_names.py", source, Language::Python).is_empty());
    assert_eq!(stateless("names.py", source, Language::Python).len(), 1);
}
