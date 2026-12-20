use crate::checks::definitions::CheckLanguages;
use crate::checks::registry::file_checks;

#[test]
fn exports_exact_check_metadata() {
    let expected = [
        ("SAFE-23", CheckLanguages::PythonOnly, "Bounded Tenacity Retries"),
        (
            "SAFE-39",
            CheckLanguages::ScriptOnly,
            "TypeScript & JavaScript Async, Runtime, and Type Hygiene",
        ),
        (
            "SAFE-40",
            CheckLanguages::PythonOnly,
            "Python Async Hygiene, Mutable Defaults, Closures, and Legacy Packages",
        ),
        (
            "SAFE-42",
            CheckLanguages::RustOnly,
            "Rust Safety, Panic, and Footgun Hygiene",
        ),
    ];
    for (check_id, languages, title) in expected {
        let check = file_checks()
            .iter()
            .find(|check| check.check_id == check_id)
            .expect("registered check");
        assert_eq!(check.languages, languages);
        assert_eq!(check.title, title);
    }
}
