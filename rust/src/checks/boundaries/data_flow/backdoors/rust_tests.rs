use super::check_test_backdoors;
use crate::checks::boundaries::data_flow::common::test_support::{finding_lines, parse_rust};
use crate::syntax::ParsedFile;

fn lines(parsed: &ParsedFile) -> Vec<usize> {
    finding_lines(parsed, check_test_backdoors)
}

fn rust_lines(source: &str) -> Vec<usize> {
    lines(&parse_rust("src/auth.rs", source))
}

#[test]
fn flags_rust_test_and_auth_bypass_env_reads() {
    let source = r##"fn authenticate() {
    let a = std::env::var("TEST_MODE");
    let b = env::var("DISABLE_AUTH");
    let c = env::var_os("TEST_MODE");
    let d = option_env!("SKIP_AUTH");
    let e = ::std::env::var("PYTEST_CURRENT_TEST");
    let f = env::var(r#"BYPASS_AUTH"#);
    let g = env::var("FAKE_AUTH");
    let h = env::var("MOCK_MODE");
    let i = env::var("TESTING");
    let j = env::var("VITEST");
    let k = env::var("JEST_WORKER_ID");
    let l = env::var("IS_TEST");
    let m = env::var("UNIT_TEST");
    let n = env::var("IN_TEST");
}"##;
    assert_eq!(rust_lines(source), (2..=15).collect::<Vec<_>>());
}

#[test]
fn flags_cfg_test_only_inside_production_functions() {
    let source = r#"fn administrator(admin: bool) -> Result<bool, ()> {
    if cfg!(test) {
        return Ok(admin);
    }
    Ok(false)
}"#;
    assert_eq!(rust_lines(source), vec![2]);
    let module_constant = "const COMPILED_FOR_TEST: bool = cfg!(test);\n";
    assert!(rust_lines(module_constant).is_empty());
}

#[test]
fn exempts_rust_test_scopes_and_test_files() {
    let attributed = r#"#[cfg(test)]
mod tests {
    fn helper() { let _ = env::var("TEST_MODE"); }
}
#[test]
fn unit() { let _ = option_env!("SKIP_AUTH"); }"#;
    assert!(rust_lines(attributed).is_empty());
    let plain_module = r#"mod tests {
    fn helper() { if cfg!(test) { return; } }
}"#;
    assert!(rust_lines(plain_module).is_empty());
    let backdoor = "fn helper() { let _ = env::var(\"TEST_MODE\"); }\n";
    assert!(lines(&parse_rust("tests/auth.rs", backdoor)).is_empty());
}

#[test]
fn exempts_rust_lookalikes_and_production_settings() {
    let source = r##"const NAMES: &[&str] = &["TEST_MODE", "DISABLE_AUTH"];
const LABEL: &str = "cfg!(test)";
fn production(name: &str) {
    let _ = env::var("DATABASE_URL");
    let _ = env::var_os(name);
    let _ = other::env::var("TEST_MODE");
    let _ = option_env!("DATABASE_URL");
    let _ = cfg!(feature = "test");
}"##;
    assert!(rust_lines(source).is_empty());
}
