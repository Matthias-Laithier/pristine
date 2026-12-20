use super::tests::{check, parsed};
use super::*;
use crate::checks::composition::architecture_a::extract_singleton_facts_from_parsed;
use crate::checks::composition::architecture_a::singleton_facts::extract_rust_singletons;
use crate::checks::composition::architecture_a::test_support::{expect_locations, fixtures};
use crate::syntax::Language;

const CLIENT: &str = "pub fn client() -> reqwest::Client {\n    reqwest::Client::new()\n}\n";
const BUILDER: &str = "pub fn builder() -> reqwest::ClientBuilder {\n    reqwest::Client::builder()\n}\n";
const SHARED_TREE: &[(&str, &str)] = fixtures![
    "Cargo.toml" => "[package]\nname = \"app\"\n",
    "src/shared.rs" => CLIENT,
    "src/a.rs" => "pub fn a() -> reqwest::Client {\n    crate::shared::client()\n}\n",
    "src/b.rs" => "pub fn b() -> reqwest::Client {\n    crate::shared::client()\n}\n",
];
const EXEMPT_TREE: &[(&str, &str)] = fixtures![
    "Cargo.toml" => "[package]\nname = \"app\"\n",
    "src/a.rs" => CLIENT,
    "src/cfg.rs" => "#[cfg(test)]\nmod tests {\n    fn client() -> reqwest::Client {\n        reqwest::Client::new()\n    }\n}\n",
    "src/attribute.rs" => "#[test]\nfn client() -> reqwest::Client {\n    reqwest::Client::new()\n}\n",
    "src/plain.rs" => "mod tests {\n    fn client() -> reqwest::Client {\n        reqwest::Client::new()\n    }\n}\n",
    "tests/client.rs" => CLIENT,
    "src/tests_support.rs" => CLIENT,
];
const MONOREPO_TREE: &[(&str, &str)] = fixtures![
    "crates/a/Cargo.toml" => "[package]\nname = \"a\"\n",
    "crates/a/src/lib.rs" => CLIENT,
    "crates/b/Cargo.toml" => "[package]\nname = \"b\"\n",
    "crates/b/src/lib.rs" => CLIENT,
];

#[test]
fn extracts_rust_facts_from_parsed_source() {
    let production = parsed("src/client.rs", Language::Rust, CLIENT);
    assert_eq!(
        extract_singleton_facts_from_parsed(&production),
        Some(vec![(String::from("reqwest::Client"), 2)])
    );
    for path in [
        "tests/client.rs",
        "src/tests.rs",
        "src/tests_support.rs",
        "src/client_tests.rs",
        "src/client_test.rs",
        "benches/client.rs",
        "examples/client.rs",
        "test_helpers/client.rs",
        "src/testutil.rs",
        "src/test_util.rs",
        "src/test_utils.rs",
        "src/testing.rs",
    ] {
        let test_file = parsed(path, Language::Rust, CLIENT);
        assert_eq!(extract_singleton_facts_from_parsed(&test_file), None, "{path}");
    }
}

#[test]
fn skips_rust_test_scopes() {
    for source in [
        "#[cfg(test)]\nmod tests {\n    fn f() { reqwest::Client::new(); }\n}\n",
        "#[test]\nfn f() { reqwest::Client::new(); }\n",
        "mod tests {\n    fn f() { reqwest::Client::new(); }\n}\n",
    ] {
        let parsed = parsed("src/lib.rs", Language::Rust, source);
        assert_eq!(extract_singleton_facts_from_parsed(&parsed), Some(Vec::new()));
    }
}

#[test]
fn detects_each_rust_singleton_family() {
    for (expression, key) in [
        ("reqwest::Client::new()", "reqwest::Client"),
        ("reqwest::Client::builder()", "reqwest::Client"),
        ("reqwest::ClientBuilder::new()", "reqwest::Client"),
        ("PgPoolOptions::new()", "sqlx::PgPool"),
        ("MySqlPoolOptions::new()", "sqlx::MySqlPool"),
        ("SqlitePoolOptions::new()", "sqlx::SqlitePool"),
        ("PgPool::connect(\"db\")", "sqlx::PgPool"),
        ("SqlitePool::connect(\"db\")", "sqlx::SqlitePool"),
        ("redis::Client::open(\"redis://localhost\")", "redis::Client"),
        ("tokio::runtime::Runtime::new()", "tokio::runtime::Runtime"),
        ("Builder::new_multi_thread()", "tokio::runtime::Runtime"),
    ] {
        let source = format!("pub fn make() {{\n    let _ = {expression};\n}}\n");
        let parsed = parsed("src/lib.rs", Language::Rust, &source);
        let facts = extract_rust_singletons(&parsed);
        assert!(facts.contains(&(key.to_string(), 2)), "{expression}: {facts:?}");
    }
    let local = "struct ClientBuilder;\nimpl ClientBuilder {\n    fn new() -> Self { Self }\n}\nfn f() { ClientBuilder::new(); }\n";
    let parsed = parsed("src/lib.rs", Language::Rust, local);
    assert!(extract_rust_singletons(&parsed).is_empty());
}

#[test]
fn flags_duplicate_rust_clients_through_disk_fallback() {
    let findings = check(
        "dep10-rust-duplicates",
        fixtures![
            "Cargo.toml" => "[package]\nname = \"app\"\n",
            "src/a.rs" => CLIENT,
            "src/b.rs" => BUILDER,
        ],
    );
    expect_locations(&findings, &[("src/a.rs", 2), ("src/b.rs", 2)]);
    assert!(
        findings
            .iter()
            .all(|finding| finding.severity == Severity::Error && finding.message.contains("reqwest::Client"))
    );
}

#[test]
fn exempts_benchmark_runtimes_but_flags_source_runtimes() {
    let runtime = "pub fn runtime() {\n    let _ = tokio::runtime::Runtime::new();\n}\n";
    let benchmark_findings = check(
        "dep10-rust-benches",
        fixtures![
            "Cargo.toml" => "[package]\nname = \"app\"\n",
            "benches/a.rs" => runtime,
            "benches/b.rs" => runtime,
        ],
    );
    assert!(benchmark_findings.is_empty());
    let source_findings = check(
        "dep10-rust-source-runtimes",
        fixtures![
            "Cargo.toml" => "[package]\nname = \"app\"\n",
            "src/a.rs" => runtime,
            "src/b.rs" => runtime,
        ],
    );
    expect_locations(&source_findings, &[("src/a.rs", 2), ("src/b.rs", 2)]);
}

#[test]
fn allows_shared_tested_and_independent_cargo_root_clients() {
    for (label, files) in [
        ("dep10-rust-shared", SHARED_TREE),
        ("dep10-rust-exempt", EXEMPT_TREE),
        ("dep10-rust-monorepo", MONOREPO_TREE),
    ] {
        assert!(check(label, files).is_empty(), "{label}");
    }
}
