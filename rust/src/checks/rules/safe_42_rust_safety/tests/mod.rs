mod locks;
mod rules;

use super::{CHECK, check_rust_safety, is_in_rust_test_scope};
use crate::checks::definitions::CheckLanguages;
use crate::files::is_test_path;
use crate::reports::findings::Finding;
use crate::syntax::{Language, ParsedFile};

const TEST_MODULES: &str = include_str!("fixtures/test_modules.rs.txt");
const SCOPE_MARKERS: &str = include_str!("fixtures/scope_markers.rs.txt");

fn parse(path: &str, language: Language, source: &str) -> ParsedFile {
    ParsedFile::parse(path.to_string(), language, source.to_string(), is_test_path(path)).expect("source should parse")
}

fn check_rust(path: &str, source: &str) -> Vec<Finding> {
    check_rust_safety(&parse(path, Language::Rust, source))
}

fn rust(source: &str) -> Vec<Finding> {
    check_rust("src/service.rs", source)
}

fn lines(findings: &[Finding]) -> Vec<usize> {
    findings.iter().map(|finding| finding.line).collect()
}

fn assert_messages(findings: &[Finding], needles: &[(usize, &str)]) {
    for &(index, needle) in needles {
        let message = &findings[index].message;
        assert!(message.contains(needle), "{message} lacks {needle}");
    }
}

#[test]
fn exports_check_metadata() {
    assert_eq!(CHECK.check_id, "SAFE-42");
    assert_eq!(CHECK.title, "Rust Safety, Panic, and Footgun Hygiene");
    assert_eq!(CHECK.languages, CheckLanguages::RustOnly);
}

#[test]
fn recognizes_every_test_attribute_form() {
    let source = r#"#[async_std::test]
async fn one() {
    load().unwrap();
}
#[rstest]
fn two() {
    load().unwrap();
}
#[proptest]
fn three() {
    load().unwrap();
}
#[cfg(all(test, feature = "slow"))]
mod gated {
    fn four() {
        load().unwrap();
    }
}
fn production() {
    load().unwrap();
}
"#;
    assert_eq!(lines(&rust(source)), [20]);
}

#[test]
fn cfg_not_test_remains_production() {
    let source = r#"#[cfg(not(test))]
fn run() -> u8 {
    load().unwrap()
}
"#;
    assert_eq!(lines(&rust(source)), [3]);
}

#[test]
fn test_modules_suppress_every_rule() {
    assert!(rust(TEST_MODULES).is_empty());
}

#[test]
fn struct_and_impl_test_attributes_suppress_findings() {
    let source = r#"#[cfg(test)]
struct Fixture {
    value: u8,
}

#[cfg(test)]
impl Fixture {
    fn load(&self) -> u8 {
        self.value
    }
}

fn production() -> u8 {
    panic!("no")
}
"#;
    assert_eq!(lines(&rust(source)), [14]);
}

#[test]
fn public_test_scope_helper_detects_markers() {
    let parsed = parse("src/lib.rs", Language::Rust, SCOPE_MARKERS);
    assert_eq!(lines(&check_rust_safety(&parsed)), [13]);
    let functions = parsed.nodes_of(&["function_item"]);
    assert_eq!(functions.len(), 3);
    assert!(is_in_rust_test_scope(&parsed, functions[0]));
    assert!(is_in_rust_test_scope(&parsed, functions[1]));
    assert!(!is_in_rust_test_scope(&parsed, functions[2]));
    let modules = parsed.nodes_of(&["mod_item"]);
    assert_eq!(modules.len(), 1);
    assert!(is_in_rust_test_scope(&parsed, modules[0]));
}

#[test]
fn test_files_and_other_languages_are_exempt() {
    let bad = "fn fail() -> u8 { panic!(\"boom\") }\n";
    assert!(check_rust("tests/handler.rs", bad).is_empty());
    assert!(check_rust("src/service_test.rs", bad).is_empty());
    let python = parse(
        "app/service.py",
        Language::Python,
        "def fail():\n    raise RuntimeError\n",
    );
    assert!(check_rust_safety(&python).is_empty());
}

#[test]
fn non_production_cargo_targets_are_exempt() {
    let source = "fn fail() {\n    load().unwrap();\n    panic!(\"boom\");\n    unsafe {}\n}\n";
    for path in [
        "benches/bench.rs",
        "examples/demo.rs",
        "build.rs",
        "src/test_helpers/mod.rs",
        "src/testutil.rs",
        "src/test_util.rs",
        "src/test_utils.rs",
        "src/testing.rs",
    ] {
        assert!(check_rust(path, source).is_empty(), "{path}");
    }
    for path in ["src/lib.rs", "src/main.rs", "src/bin/tool.rs"] {
        let findings = check_rust(path, source);
        assert_eq!(lines(&findings), [2, 3, 4], "{path}");
        assert_messages(&findings, &[(0, "`.unwrap()`"), (1, "`panic!`"), (2, "`unsafe`")]);
    }
}

#[test]
fn findings_are_sorted_and_deduplicated() {
    let source = r#"fn fail() {
    panic!("one");
    dbg!(1);
    panic!("two");
}
"#;
    let findings = rust(source);
    assert_eq!(lines(&findings), [2, 3, 4]);
    assert!(findings.windows(2).all(|pair| pair[0].line <= pair[1].line));
}
