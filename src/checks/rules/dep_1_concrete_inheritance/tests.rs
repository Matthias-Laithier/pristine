use super::check_concrete_inheritance;
use crate::checks::composition::oop_and_imports::test_support::{lines, parse};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::Language;

const STORAGE: &str = "class FileStorage:\n    def __init__(self, root):\n        self.root = root\n\n    def save(self, name, data):\n        path = self.root / name\n        path.write_bytes(data)\n";
const VARIANT: &str =
    "\n\nclass EncryptedFileStorage(FileStorage):\n    def save(self, name, data):\n        super().save(name, data)\n";

fn concrete(path: &str, source: &str, language: Language) -> Vec<Finding> {
    check_concrete_inheritance(&parse(path, source, language))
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
