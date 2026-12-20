use super::run;
use crate::checks::testing::suite_b::test_support::{lines, parse};
use crate::syntax::Language;

const TRANSITIVE_HELPERS: &str = r#"fn inner(value: u8) {
    assert_eq!(value, 1);
}
fn outer(value: u8) {
    inner(value);
}
#[test]
fn delegated() { outer(1); }
#[test]
fn smokes() {
    let x = compute(1);
    let _ = x;
}
fn compute(value: u8) -> u8 { value }
"#;

fn checked(source: &str) -> Vec<(usize, &'static str)> {
    lines(&run(&parse("src/lib.rs", source, Language::Rust)))
}

fn allows_body(body: &str) -> bool {
    let source = format!("#[test]\nfn evidence() {{ {body} }}\n");
    run(&parse("src/lib.rs", &source, Language::Rust)).is_empty()
}

#[test]
fn allows_assertion_macro_families() {
    for body in [
        "assert_snapshot!(value);",
        "insta::assert_debug_snapshot!(value);",
        "assert_matches!(value, Some(_));",
        "pretty_assertions::assert_eq!(value, 1);",
        "prop_assert!(value);",
        "prop_assert_eq!(value, 1);",
        "proptest::prop_assert_ne!(value, 2);",
        "insta::with_settings!({filters => vec![]}, { assert_snapshot!(value); });",
        "proptest!();",
        "quickcheck!();",
    ] {
        assert!(allows_body(body), "{body}");
    }
}

#[test]
fn allows_named_assertion_helpers() {
    for body in [
        "crate::run_ui_tests(\"ui\");",
        "crate::is_unpin::<Value>();",
        "is_send::<Value>();",
        "is_sync::<Value>();",
        "test_case();",
        "test_path();",
        "trybuild();",
        "trybuild::TestCases::new();",
        "value.assert_ready();",
        "value.expect_ready();",
        "value.verify_ready();",
        "value.check_ready();",
        "command().debug_assert();",
        "cli.debug_assert();",
    ] {
        assert!(allows_body(body), "{body}");
    }
}

#[test]
fn follows_same_file_helpers_transitively() {
    assert_eq!(checked(TRANSITIVE_HELPERS), [(10, "error")]);
}

#[test]
fn allows_custom_result_aliases_quickcheck_and_snapshot() {
    let source = concat!(
        "#[test] fn alias_result() -> LemmyResult<()> { load()?; Ok(()) }\n",
        "#[test] fn prop() { quickcheck::quickcheck(prop_fn as fn(u8) -> bool); }\n",
        "#[test] fn snap() { snapshot!(format!(\"ok\")); }\n",
    );
    assert!(checked(source).is_empty());
}

#[test]
fn allows_const_compile_time_assertions() {
    for body in ["const _: Foo = Foo::new();", "const _: () = { Foo::new() };"] {
        assert!(allows_body(body), "{body}");
    }
}

#[test]
fn allows_typed_wildcard_lets() {
    for body in ["let _: Router = build_router();", "let _: fn(i32) -> i32 = foo;"] {
        assert!(allows_body(body), "{body}");
    }
}

#[test]
fn flags_assertion_free_wildcard_statements() {
    for body in [
        "let _ = compute(1);",
        "let router: Router = build_router();",
        "let _: Router;",
        "println!(\"running\");",
    ] {
        assert!(!allows_body(body), "{body}");
    }
}

#[test]
fn warns_on_only_debug_assertions_and_allows_mixed_assertions() {
    let source = concat!(
        "fn debug_helper(v: u8) { debug_assert_eq!(v, 1); }\n",
        "#[test]\n",
        "fn only_debug() { debug_assert!(ready); }\n",
        "#[test]\n",
        "fn only_debug_eq() { std::debug_assert_eq!(value, 1); }\n",
        "#[test]\n",
        "fn only_debug_ne() { debug_assert_ne!(value, 2); }\n",
        "#[test]\n",
        "fn only_debug_via_helper() { debug_helper(1); }\n",
        "#[test]\n",
        "fn mixed_debug_and_release() {\n",
        "    debug_assert_eq!(value, 1);\n",
        "    assert_eq!(value, 1);\n",
        "}\n",
    );
    let found = run(&parse("src/lib.rs", source, Language::Rust));
    assert_eq!(
        lines(&found),
        [(3, "warning"), (5, "warning"), (7, "warning"), (9, "warning")]
    );
    assert!(found.iter().all(|item| item.message.contains("debug_assert*")));
}
