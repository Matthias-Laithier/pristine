use super::run;
use crate::checks::testing::suite_b::test_support::{lines, parse};
use crate::syntax::Language;

const IGNORED_SETUP_FIXTURE: &str = concat!(
    "fn production(p: &std::path::Path) {\n",
    "    let _ = std::fs::write(p, \"prod\");\n",
    "}\n",
    "#[test]\n",
    "fn discarded_setup(p: &std::path::Path) {\n",
    "    let _ = std::fs::create_dir_all(p);\n",
    "    let _ = fs::write(p, \"data\");\n",
    "    std::fs::File::create(p).ok();\n",
    "    let _ = tokio::fs::write(p, \"async\").await;\n",
    "    let _ = fs::remove_dir_all(p);\n",
    "    let _ = fs::remove_file(p);\n",
    "    let _ = std::fs::set_permissions(p, perms);\n",
    "    let _ = compute(1);\n",
    "    let res = fs::write(p, \"checked\");\n",
    "    fs::write(p, \"unwrapped\").unwrap();\n",
    "    assert!(res.is_ok());\n",
    "}\n",
    "#[cfg(test)]\n",
    "mod tests {\n",
    "    struct Guard(std::path::PathBuf);\n",
    "    impl Drop for Guard {\n",
    "        fn drop(&mut self) {\n",
    "            let _ = std::fs::write(&self.0, \"cleanup\");\n",
    "        }\n",
    "    }\n",
    "    fn helper(p: &std::path::Path) {\n",
    "        let _ = fs::copy(p, p);\n",
    "    }\n",
    "}\n",
);

#[test]
fn aligns_rust_test_function_detection_and_excludes_cfg_only_helpers() {
    let source = concat!(
        "#[cfg(test)]\n",
        "fn cfg_helper() { let x = 1; }\n",
        "#[cfg(all(test, unix))]\n",
        "fn cfg_all_helper() { let x = 1; }\n",
        "#[sqlx::test]\n",
        "async fn empty_sqlx() { let x = 1; }\n",
        "#[test_case(1)]\n",
        "fn empty_case(x: i32) { let _ = x; }\n",
        "#[wasm_bindgen_test]\n",
        "fn empty_wasm() { let x = 1; }\n",
        "#[quickcheck]\n",
        "fn empty_quickcheck(x: u8) { let _ = x; }\n",
    );
    let found = run(&parse("src/lib.rs", source, Language::Rust));
    assert_eq!(
        lines(&found),
        [(6, "error"), (8, "error"), (10, "error"), (12, "error")]
    );
}

#[test]
fn exempts_quickcheck_outcomes_and_expected_test_cases() {
    let source = concat!(
        "#[quickcheck]\n",
        "fn returns_bool(x: u8) -> bool { x == x }\n",
        "#[proptest]\nfn property(x: u8) -> proptest::test_runner::TestCaseResult { validate(x)?; Ok(()) }\n",
        "#[quickcheck::quickcheck]\n",
        "fn returns_test_result(x: u8) -> quickcheck::TestResult { TestResult::from_bool(x == x) }\n",
        "#[test_case(1, 2 => 3)]\n",
        "fn expected_case(a: i32, b: i32) -> i32 { a + b }\n",
        "#[test_matrix([1, 2] => 3)]\n",
        "fn expected_matrix(a: i32) -> i32 { a + 1 }\n",
    );
    assert!(run(&parse("src/lib.rs", source, Language::Rust)).is_empty());
}

#[test]
fn warns_on_ignored_known_fallible_setup_and_exempts_cleanup_and_checked_calls() {
    let found = run(&parse("src/lib.rs", IGNORED_SETUP_FIXTURE, Language::Rust));
    assert_eq!(
        lines(&found),
        [
            (6, "warning"),
            (7, "warning"),
            (8, "warning"),
            (9, "warning"),
            (27, "warning")
        ]
    );
    assert!(
        found
            .iter()
            .all(|item| item.message.contains("ignored fallible test setup"))
    );
    let quickcheck = "#[quickcheck]\nfn prop(p: std::path::PathBuf) {\n    let _ = fs::write(&p, \"x\");\n}\n";
    assert_eq!(
        lines(&run(&parse("src/lib.rs", quickcheck, Language::Rust))),
        [(2, "error"), (3, "warning")]
    );
}
