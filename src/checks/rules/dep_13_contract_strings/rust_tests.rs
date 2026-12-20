use rustc_hash::FxHashMap;

use super::{extract_contract_hits, run_at};
use crate::checks::composition::architecture_b::tests::support::{
    Finding, Severity, TempRepo, assert_locations, fixtures, repo,
};
use crate::reports::outcomes::ContractHit;

static RUST_EXTRACTION: &str = r##"#[get("/api/users")]
fn production() {
    bus.publish("order.created", payload);
    app.route(r#"/v1/raw"#, get(production));
    let fixture = r#"fetch("/api/ignored")"#;
    fetch("/api/fetch");
    let check_id = "STR-1";
}
#[cfg(test)]
fn cfg_test() { app.route("/api/cfg", get(production)); }
#[test]
fn test_fn() { bus.publish("test.event", payload); }
mod tests {
    fn helper() { app.route("/api/mod", get(production)); }
}
"##;
static RUST_FILES: &[(&str, &str)] = fixtures![
    "backend/a.rs" => "#[get(\"/api/users\")]\nfn a() {}\n",
    "backend/b.rs" => "fn b() {\n    app.route(r#\"/api/users\"#, get(a));\n}\n",
    "backend/c.rs" => "fn c() { client.get(\"/api/users\"); }\n",
];
static CROSS_LANGUAGE_FILES: &[(&str, &str)] = fixtures![
    "backend/routes.rs" => "#[post(\"/api/orders\")]\nfn orders() { bus.publish(\"order.created\", payload); }\n",
    "backend/upper.RS" => "#[get(\"/api/health\")]\nfn health() {}\n",
    "web/client.ts" => "fetch(\"/api/orders\");\nfetch(\"/api/health\");\nbus.subscribe(\"order.created\");\n",
    "worker/events.py" => "bus.subscribe(\"order.created\")\n",
];
static RUST_EVENT_FILES: &[(&str, &str)] = fixtures![
    "backend/producer.rs" => "fn send() { bus.publish(\"order.created\", payload); }\n",
    "backend/consumer.rs" => "fn recv() { bus.subscribe(\"order.created\", handler); }\n",
];
static EXEMPT_FILES: &[(&str, &str)] = fixtures![
    "backend/constants.rs" => "#[get(\"/api/single\")]\nfn constant() {}\n",
    "backend/single.rs" => "#[get(\"/api/single\")]\nfn single() {}\n",
    "backend/a_tests.rs" => "#[get(\"/api/single\")]\nfn test_a() {}\n",
    "backend/tests.rs" => "#[get(\"/api/single\")]\nfn test_all() {}\n",
    "backend/tests_support.rs" => "#[get(\"/api/single\")]\nfn support() {}\n",
    "backend/cfg.rs" => "#[cfg(test)]\nfn helper() { app.route(\"/api/single\", get(single)); }\n",
];

fn run(repo: &TempRepo) -> Vec<Finding> {
    let paths = repo.code_paths();
    run_at(&paths, &repo.current, &FxHashMap::default())
}

fn simplified(hits: &[ContractHit]) -> Vec<(&str, &str, usize)> {
    hits.iter()
        .map(|(kind, value, line)| (kind.as_str(), value.as_str(), *line))
        .collect()
}

#[test]
fn extracts_rust_literals_and_skips_test_scopes() {
    let hits = extract_contract_hits("src/routes.rs", RUST_EXTRACTION);
    assert_eq!(
        simplified(&hits),
        [
            ("route", "/api/users", 1),
            ("event", "order.created", 3),
            ("route", "/v1/raw", 4),
            ("route", "/api/fetch", 6),
        ]
    );
}

#[test]
fn skips_rust_test_and_contract_paths() {
    for path in [
        "src/a_tests.rs",
        "src/tests.rs",
        "src/tests_support.rs",
        "src/test_support.rs",
        "src/constants.rs",
    ] {
        assert!(extract_contract_hits(path, RUST_EXTRACTION).is_empty(), "{path}");
    }
}

#[test]
fn flags_routes_across_three_rust_files() {
    let repo = repo("dep13-rust-files", RUST_FILES);
    assert_locations(
        &run(&repo),
        &[
            ("backend/a.rs", 1, Severity::Warning),
            ("backend/b.rs", 2, Severity::Warning),
            ("backend/c.rs", 1, Severity::Warning),
        ],
    );
}

#[test]
fn separates_rust_ecosystem_from_script_and_python() {
    let repo = repo("dep13-rust-script-python", CROSS_LANGUAGE_FILES);
    assert!(run(&repo).is_empty());
}

#[test]
fn flags_duplicate_events_across_rust_files() {
    let repo = repo("dep13-rust-events", RUST_EVENT_FILES);
    assert_locations(
        &run(&repo),
        &[
            ("backend/consumer.rs", 1, Severity::Warning),
            ("backend/producer.rs", 1, Severity::Warning),
        ],
    );
}

#[test]
fn ignores_single_owner_and_exempt_files() {
    let repo = repo("dep13-rust-exempt", EXEMPT_FILES);
    assert!(run(&repo).is_empty());
}
