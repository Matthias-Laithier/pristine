use super::{mentions_environment, *};
use crate::checks::boundaries::data_flow::common::test_support::{
    finding_lines, parse, parse_rust, parse_script, parse_test,
};
use fixtures_python_basic::*;
use fixtures_python_flow::*;
use fixtures_script::*;

mod fixtures_python_basic;
mod fixtures_python_flow;
mod fixtures_script;

fn lines(parsed: &ParsedFile) -> Vec<usize> {
    finding_lines(parsed, check_scattered_settings)
}

#[test]
fn reads_inside_functions_are_reported() {
    assert_eq!(lines(&parse("billing.py", READS)), vec![6, 10, 14]);
}

#[test]
fn writes_dynamic_process_and_pytest_reads_are_exempt() {
    assert!(lines(&parse("billing.py", WRITES_EXEMPT)).is_empty());
}

#[test]
fn config_settings_modules_and_tests_are_exempt() {
    for path in [
        "billing/config.py",
        "billing/settings.py",
        "billing/config/database.py",
        "billing/settings/database.py",
    ] {
        assert!(lines(&parse(path, READ_ONE)).is_empty(), "{path}");
    }
    assert!(lines(&parse_test("tests/test_billing.py", READ_ONE)).is_empty());
}

#[test]
fn entrypoints_and_scripts_are_reported() {
    for path in [
        "billing/__main__.py",
        "billing/main.py",
        "scripts/backfill.py",
        "app/config_loader.py",
    ] {
        assert_eq!(lines(&parse(path, READ_ONE)), vec![5], "{path}");
    }
}

#[test]
fn settings_class_modules_are_exempt() {
    assert!(lines(&parse("settings_loader.py", SETTINGS_CLASSES)).is_empty());
}

#[test]
fn constant_keys_are_resolved_and_computed_keys_skipped() {
    assert_eq!(lines(&parse("billing.py", CONSTANT_KEYS)), vec![7]);
}

#[test]
fn exact_hosted_database_url_snippet_by_path() {
    assert_eq!(lines(&parse("app/db.py", HOSTED_URL)), vec![9, 23, 26, 27, 28, 29, 30]);
    assert!(lines(&parse("app/config.py", HOSTED_URL)).is_empty());
}

#[test]
fn python_annotation_parsing_and_union_guards() {
    assert_eq!(lines(&parse("app/annotations.py", ANNOTATIONS)), vec![13, 17, 21]);
}

#[test]
fn python_bypasses_splats_parens_closures_and_flow_order() {
    assert_eq!(
        lines(&parse("app/bypasses.py", BYPASSES)),
        vec![8, 9, 10, 11, 12, 23, 24, 31, 32, 36, 38, 39]
    );
}

#[test]
fn python_shadowing_wsgi_config_loader_and_subprocesses_are_clean() {
    assert!(lines(&parse("app/clean.py", CLEAN_PY)).is_empty());
}

#[test]
fn script_lexical_scopes_aliases_spreads_and_forwarding() {
    assert_eq!(
        lines(&parse_script("app/aliases.ts", SCOPES)),
        vec![4, 15, 23, 32, 37, 38, 39, 40, 41, 42, 43]
    );
}

#[test]
fn script_esm_imports_readonly_types_map_get_and_destructured_params() {
    assert_eq!(
        lines(&parse_script("app/types.ts", ESM_READS)),
        vec![7, 8, 9, 10, 11, 19, 20, 23, 24, 25]
    );
}

#[test]
fn script_false_positive_traps_stay_clean() {
    assert!(lines(&parse_script("app/clean.ts", CLEAN_JS)).is_empty());
}

#[test]
fn script_config_path_boundaries() {
    for path in [
        "apps/web/vite.config.ts",
        "drizzle.config.ts",
        "eslint.config.mjs",
        "src/config/db.ts",
        "src/settings/auth.ts",
    ] {
        assert!(lines(&parse_script(path, CONFIG_READ)).is_empty(), "{path}");
    }
    for path in ["src/services/billing.config.ts", "src/config-loader.ts", "main.ts"] {
        assert_eq!(lines(&parse_script(path, CONFIG_READ)), vec![1], "{path}");
    }
}

#[test]
fn settings_reads_exempt_public_and_process_values() {
    assert_eq!(lines(&parse_script("application.ts", PUBLIC_READS)), vec![1, 3, 8, 11]);
}

#[test]
fn imported_process_is_not_the_node_global() {
    assert!(lines(&parse_script("application.ts", FAKE_PROCESS)).is_empty());
}

#[test]
fn process_bindings_do_not_leak_between_siblings() {
    assert_eq!(lines(&parse_script("application.ts", SIBLING_SCOPES)), vec![2, 4, 8]);
}

#[test]
fn environment_prefilter_uses_identifier_boundaries() {
    for (word, marked) in [
        ("prevent", false),
        ("event", false),
        ("inventory", false),
        ("revenue", false),
        ("convenience", false),
        ("envelope", false),
        ("seven", false),
        ("eleven", false),
        ("env", true),
        ("myEnv", true),
        ("my_env", true),
        ("env_vars", true),
        ("envMap", true),
        ("environ", true),
        ("getenv", true),
        ("setenv", true),
        ("ENV", true),
        ("ProcessEnv", true),
        ("process", true),
        ("dotenv", true),
        ("_Environ", true),
    ] {
        let path = if marked { "app/env.ts" } else { "app/clean.ts" };
        let parsed = parse_script(path, &format!("// {word}\n"));
        assert_eq!(mentions_environment(&parsed), marked, "{word}");
    }
}

#[test]
fn rust_direct_env_reads_are_reported_with_process_exemptions() {
    assert_eq!(
        lines(&parse_rust("src/production.rs", RUST_READS)),
        vec![2, 3, 4, 5, 6, 7, 8, 9, 10]
    );
}

#[test]
fn rust_config_services_and_test_paths_are_exempt() {
    for path in [
        "src/config.rs",
        "src/settings.rs",
        "src/services.rs",
        "src/config/db.rs",
        "src/settings/db.rs",
        "src/services/db.rs",
        "tests/env.rs",
    ] {
        assert!(lines(&parse_rust(path, RUST_EXEMPT)).is_empty(), "{path}");
    }
    let mut parsed = parse_rust("src/production.rs", RUST_EXEMPT);
    parsed.is_test = true;
    assert!(lines(&parsed).is_empty());
}

#[test]
fn rust_inline_exempt_modules_and_test_items_are_skipped() {
    assert_eq!(lines(&parse_rust("src/production.rs", RUST_INLINE)), vec![13]);
}
