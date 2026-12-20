use super::check_transport_safety;
use crate::checks::boundaries::execution_a::common;
use crate::reports::findings::Finding;
use crate::reports::findings::Severity::{Error, Warning};
use crate::syntax::{Language, ParsedFile};

const BAD_RESOURCES: &str = include_str!("../fixtures/bad_resources.txt");
const GOOD_RESOURCES: &str = include_str!("../fixtures/good_resources.txt");
const DISABLED_TLS: &str = include_str!("../fixtures/flags_disabled_tls_and_unmanaged_clients_source.txt");
const EXIT_STACK: &str =
    include_str!("../fixtures/allows_exit_stack_and_exempts_cleanup_without_nested_duplicates_source.txt");
const FACTORIES: &str = include_str!("../fixtures/exempts_as_patterns_and_client_factories_source.txt");
const ACQUIRE: &str = include_str!("../fixtures/exempts_nonblocking_and_timed_acquire_in_conditional_tests_source.txt");
const RUST_TLS: &str = include_str!("../fixtures/rust_tls_verification_overrides_are_errors_source.txt");

fn python(path: &str, source: &str) -> Vec<Finding> {
    common::run_python(check_transport_safety, path, source)
}

fn rust(path: &str, source: &str) -> Vec<Finding> {
    common::run_rust(check_transport_safety, path, source)
}

fn script(stem: &str, extension: &str, source: &str) -> Vec<Finding> {
    common::run_script(check_transport_safety, stem, extension, source)
}

#[test]
fn flags_disabled_tls_across_languages() {
    let rust = ParsedFile::parse(
        "src/tls.rs".into(),
        Language::Rust,
        "fn f(b: ClientBuilder) { let _ = b.danger_accept_invalid_certs(true); }\n".into(),
        false,
    )
    .unwrap();
    assert_eq!(check_transport_safety(&rust).len(), 1);
}

#[test]
fn transport_tls_and_resource_rules_keep_their_severities() {
    common::assert_lines(&python("services/http.py", DISABLED_TLS), [3, 3], Error);
    let tls = "export const tlsOptions = { rejectUnauthorized: false };\n";
    common::assert_lines(&script("services/tls", "ts", tls), [1], Error);
    assert_eq!(common::line_numbers(&python("services/managed.py", EXIT_STACK)), [10]);
    assert!(python("services/factories.py", FACTORIES).is_empty());
    let mut found = python("services/bad_res.py", BAD_RESOURCES);
    found.extend(python("services/good_res.py", GOOD_RESOURCES));
    common::assert_lines(&found, [4, 7, 10, 13], Warning);
    common::assert_lines(&python("services/pool.py", ACQUIRE), [12, 14], Warning);
}

#[test]
fn transport_leaks_and_rust_overrides_are_scoped_to_production() {
    let http = "import aiohttp\nimport httpx\ndef leak_inside_open() -> object:\n    with open('cfg.txt') as f:\n        client = httpx.Client()\n        return client.base_url\ndef bad_ssl() -> object:\n    return aiohttp.TCPConnector(ssl=(False))\n";
    let non_http = "def fetch_task(tasks) -> object:\n    return tasks.get(verify=False)\n";
    let mut found = python("services/http_cases.py", http);
    found.extend(python("services/tasks.py", non_http));
    let mut lines = common::line_numbers(&found);
    lines.sort_unstable();
    assert_eq!(lines, [5, 8]);
    assert!(found.iter().all(|finding| finding.severity == Error));
    let test =
        "import httpx\ndef test_client() -> object:\n    client = httpx.Client(verify=False)\n    return client\n";
    assert!(python("tests/test_http.py", test).is_empty());
    common::assert_lines(&rust("src/tls.rs", RUST_TLS), [3, 4], Error);
    let tests = "#[cfg(test)]\nmod tests {\n    fn helper() { client.danger_accept_invalid_certs(true); }\n}\n#[test]\nfn tls_test() { client.danger_accept_invalid_hostnames(true); }\n";
    assert!(rust("src/tls.rs", tests).is_empty());
    assert!(
        rust(
            "tests/tls.rs",
            "fn helper() { client.danger_accept_invalid_certs(true); }\n"
        )
        .is_empty()
    );
}
