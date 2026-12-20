mod python;

use super::check_swallowed_failures;
use crate::checks::boundaries::execution_a::common;
use crate::reports::findings::Finding;
use crate::reports::findings::Severity::Warning;

const RUST_FAILURES: &str = include_str!("fixtures/rust_empty_error_handlers_and_bare_ok_are_reported_source.txt");

fn rust(path: &str, source: &str) -> Vec<Finding> {
    common::run_rust(check_swallowed_failures, path, source)
}

fn script(stem: &str, extension: &str, source: &str) -> Vec<Finding> {
    common::run_script(check_swallowed_failures, stem, extension, source)
}

#[test]
fn rust_empty_error_handlers_are_reported_only_outside_tests() {
    common::assert_lines(&rust("src/result.rs", RUST_FAILURES), [3, 4, 8, 10], Warning);
    let tests = "#[cfg(test)]\nmod tests {\n    fn helper() {\n        match result { Err(_) => {} }\n        result.ok();\n    }\n}\n#[test]\nfn result_test() { if let Err(_) = result {} }\n";
    assert!(rust("src/result.rs", tests).is_empty());
    assert!(rust("tests/result.rs", "fn helper() { result.ok(); }\n").is_empty());
}

fn script_body(body: &str) -> Vec<Finding> {
    let source = format!("try {{ read(path); }} catch (error) {body}\n");
    script("load", "ts", &source)
}

#[test]
fn script_catch_bodies_are_classified() {
    let cases = [
        ("{}", Some((1, Warning))),
        ("{ /* best effort */ }", Some((1, Warning))),
        ("{ return null; }", Some((1, Warning))),
        ("{ return {}; }", Some((1, Warning))),
        ("{ return false; }", None),
        ("{ throw new LoadFailed(path, { cause: error }); }", None),
        ("{ console.error(error); return null; }", Some((1, Warning))),
        ("{ logger.warn(error); return null; }", None),
        (
            "{ console.error(error); return Response.json({ error: 'failed' }, { status: 500 }); }",
            None,
        ),
        ("{ console.error(error); throw error; }", None),
    ];
    for (body, expected) in cases {
        let found = script_body(body);
        assert_eq!(
            found.first().map(|finding| (finding.line, finding.severity)),
            expected,
            "{body}"
        );
    }
}

#[test]
fn script_logged_default_constants_resolve_console_and_shadowing() {
    let body = "try { read(path); } catch (error) { console.warn(error); return defaultConfig; }\n";
    for (head, expected) in [
        ("const defaultConfig = {};\n", Some((2, Warning))),
        ("const defaultConfig = { retries: 3 };\n", None),
        ("let defaultConfig = {};\n", None),
        (
            "const defaultConfig = {};\nimport { console } from './terminal';\n",
            None,
        ),
    ] {
        let found = script("load", "ts", &format!("{head}{body}"));
        assert_eq!(
            found.first().map(|finding| (finding.line, finding.severity)),
            expected,
            "{head}"
        );
    }
}
