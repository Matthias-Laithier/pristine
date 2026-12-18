use super::super::classes::concrete::check_concrete_inheritance;
use super::super::classes::stateless::check_stateless_classes;
use super::support::{lines, parse};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::Language;

const STORAGE: &str = "class FileStorage:\n    def __init__(self, root):\n        self.root = root\n\n    def save(self, name, data):\n        path = self.root / name\n        path.write_bytes(data)\n";
const VARIANT: &str =
    "\n\nclass EncryptedFileStorage(FileStorage):\n    def save(self, name, data):\n        super().save(name, data)\n";

fn concrete(path: &str, source: &str, language: Language) -> Vec<Finding> {
    check_concrete_inheritance(&parse(path, source, language))
}

fn stateless(path: &str, source: &str, language: Language) -> Vec<Finding> {
    check_stateless_classes(&parse(path, source, language))
}

#[test]
fn reports_python_concrete_override() {
    let found = concrete("storage.py", &format!("{STORAGE}{VARIANT}"), Language::Python);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].line, 10);
    assert_eq!(found[0].severity, Severity::Warning);
    assert_eq!(
        found[0].message,
        "class 'EncryptedFileStorage' subclasses concrete 'FileStorage' and overrides 'save'; wrap the base in a new class that delegates to it"
    );
}

#[test]
fn keeps_designed_python_extensions_and_tests() {
    let based = format!("{}{}", STORAGE.replace("FileStorage:", "FileStorage(Store):"), VARIANT);
    assert!(concrete("storage.py", &based, Language::Python).is_empty());
    let several = format!(
        "{STORAGE}{VARIANT}{}",
        VARIANT.replace("EncryptedFileStorage", "ZippedFileStorage")
    );
    assert!(concrete("storage.py", &several, Language::Python).is_empty());
    assert!(concrete("tests/storage.py", &format!("{STORAGE}{VARIANT}"), Language::Python).is_empty());
}

#[test]
fn reports_script_override_and_keeps_uncertain_inheritance() {
    let base = "class Ledger { settle(order) { const total = order.total; return total; } }\n";
    let variant = "class Paid extends Ledger { settle(order) { return order.paid; } }\n";
    let found = concrete("ledger.ts", &format!("{base}{variant}"), Language::TypeScript);
    assert_eq!(lines(&found), [2]);
    let multiple = format!("{base}{variant}class Other extends Ledger {{}}\n");
    assert!(concrete("ledger.ts", &multiple, Language::TypeScript).is_empty());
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
