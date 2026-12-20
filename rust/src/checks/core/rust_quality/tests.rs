use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::checks::registry::file_checks;
use crate::syntax::{Language, ParsedFile};

const RUST_QUALITY_IDS: &[&str] = &["STR-32", "STR-33", "STR-34", "STR-35", "SAFE-43", "SAFE-44"];

fn rust_quality_checks() -> Vec<&'static FileCheck> {
    RUST_QUALITY_IDS
        .iter()
        .map(|&id| {
            file_checks()
                .iter()
                .copied()
                .find(|item| item.check_id == id)
                .expect("registered check")
        })
        .collect()
}

#[test]
fn exports_expected_rust_only_check_descriptors() {
    let checks = rust_quality_checks();
    let ids: Vec<&str> = checks.iter().map(|check| check.check_id).collect();
    assert_eq!(ids, RUST_QUALITY_IDS);
    assert!(checks.iter().all(|check| check.languages == CheckLanguages::RustOnly));
}

#[test]
fn non_production_targets_are_exempt() {
    let source = r#"fn noisy(a: bool, b: bool, c: bool) {
    let _ = fs::read_to_string("a").unwrap_or_default();
}
"#;
    for path in [
        "tests/integration.rs",
        "src/service_test.rs",
        "benches/bench.rs",
        "examples/demo.rs",
        "build.rs",
        "src/test_helpers/mod.rs",
    ] {
        let is_test = path.starts_with("tests/") || path.ends_with("_test.rs");
        let parsed = ParsedFile::parse(path.to_string(), Language::Rust, source.to_string(), is_test).unwrap();
        for check in rust_quality_checks() {
            assert!((check.run)(&parsed).is_empty(), "{path} {}", check.check_id);
        }
    }
}

#[test]
fn non_rust_languages_are_exempt() {
    let python = ParsedFile::parse(
        "app/main.py".to_string(),
        Language::Python,
        "def f(a, b, c):\n    return a\n".to_string(),
        false,
    )
    .expect("parse python");
    for check in rust_quality_checks() {
        assert!((check.run)(&python).is_empty(), "{}", check.check_id);
    }
}
