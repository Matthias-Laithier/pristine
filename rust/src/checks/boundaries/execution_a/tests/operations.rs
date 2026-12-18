use super::super::common;
use super::{python, rust, script};
use crate::reports::findings::Severity::{Error, Warning};

const TASKS: &str = include_str!("../task_ownership/fixtures/tasks.txt");
const CANCELLATION: &str = include_str!("../task_ownership/fixtures/cancellation.txt");
const FORMATTED: &str = include_str!("../task_ownership/fixtures/formatted_cancellation.txt");
const OPERATIONS: &str = include_str!("../task_ownership/fixtures/script_operations.txt");
const FETCH: &str = include_str!("../http_responses/fixtures/fetch.txt");
const HTTP_PYTHON: &str = include_str!("../http_responses/fixtures/python.txt");
const ASYNC_PYTHON: &str = include_str!("../http_responses/fixtures/async_python.txt");
const ASYNC_SCRIPT: &str = include_str!("../http_responses/fixtures/async_script.txt");
const CLIENTS: &str = include_str!("../http_responses/fixtures/clients.txt");
const EXEMPT_HTTP: &str = include_str!("../http_responses/fixtures/exempt.txt");
const BAD_RESOURCES: &str = include_str!("../transport_safety/fixtures/bad_resources.txt");
const GOOD_RESOURCES: &str = include_str!("../transport_safety/fixtures/good_resources.txt");
const DISABLED_TLS: &str =
    include_str!("../transport_safety/fixtures/flags_disabled_tls_and_unmanaged_clients_source.txt");
const EXIT_STACK: &str = include_str!(
    "../transport_safety/fixtures/allows_exit_stack_and_exempts_cleanup_without_nested_duplicates_source.txt"
);
const FACTORIES: &str =
    include_str!("../transport_safety/fixtures/exempts_as_patterns_and_client_factories_source.txt");
const ACQUIRE: &str =
    include_str!("../transport_safety/fixtures/exempts_nonblocking_and_timed_acquire_in_conditional_tests_source.txt");
const RUST_TLS: &str =
    include_str!("../transport_safety/fixtures/rust_tls_verification_overrides_are_errors_source.txt");

#[test]
fn dropped_tasks_and_cancellations_are_errors() {
    common::assert_lines(&python("SAFE-5", "rates.py", TASKS), 7..=12, Error);
    let found = python("SAFE-5", "rates.py", CANCELLATION);
    common::assert_lines(&found, [8, 13, 17, 21], Error);
    assert_eq!(
        found[0].message,
        "'except asyncio.CancelledError' swallows the task's cancellation; re-raise it with a bare 'raise' after the cleanup"
    );
    let unimported = "async def refresh(asyncio):\n    asyncio.create_task(job())\n    try:\n        await job()\n    except asyncio.CancelledError:\n        pass\n";
    assert!(python("SAFE-5", "rates.py", unimported).is_empty());
    common::assert_lines(&python("SAFE-5", "rates.py", FORMATTED), [7, 11], Error);
}

#[test]
fn task_script_imports_reassignments_and_namespaces_are_resolved() {
    for extension in ["js", "ts", "tsx"] {
        let found = script("SAFE-5", "services/files", extension, OPERATIONS);
        assert_eq!(
            common::lines(&found),
            [(5, Error), (6, Error), (7, Error)],
            "{extension}"
        );
        assert_eq!(
            found[0].message,
            "'axios.get(...)' drops a known asynchronous operation; await, return, or retain and handle its promise"
        );
    }
    let types = "import type { readFile } from 'node:fs/promises';\nimport type fs from 'node:fs';\nasync function load(fs) {\n  fs.readFileSync('data');\n  readFile('data');\n  requests.get('url');\n}\n";
    assert!(script("SAFE-5", "services/files", "ts", types).is_empty());
    let reassigned = "import { type readFile, writeFile } from 'node:fs/promises';\nimport axios from 'axios';\naxios = replacement;\nfunction load() {\n  readFile('data');\n  writeFile('data', 'value');\n  axios.get('url');\n}\n";
    assert_eq!(
        common::line_numbers(&script("SAFE-5", "services/files", "ts", reassigned)),
        [6]
    );
    let namespace = "import * as files from 'node:fs';\nimport * as promises from 'node:fs/promises';\nconst load = async () => files.readFileSync('data');\nclass Store {\n  async load() { files.readFileSync('data'); promises.readFile('data'); }\n}\n";
    common::assert_lines(&script("SAFE-5", "services/files", "ts", namespace), [5], Error);
}

#[test]
fn unchecked_http_responses_are_reported_without_duplicates() {
    let found = script("SAFE-17", "services/client", "ts", FETCH);
    common::assert_lines(&found, [3, 6], Error);
    assert_eq!(
        found[0].message,
        "reads 'res.json()' without checking 'res.ok' or 'res.status'; check 'response.ok' or 'response.status' before reading the response body"
    );
    common::assert_lines(&python("SAFE-17", "services/client.py", HTTP_PYTHON), [4, 6], Error);
    let mut found = python("SAFE-17", "services/async_http.py", ASYNC_PYTHON);
    found.extend(script("SAFE-17", "services/query", "ts", ASYNC_SCRIPT));
    let mut lines = common::line_numbers(&found);
    lines.sort_unstable();
    assert_eq!(lines, [2, 5, 7, 9]);
    assert_eq!(found.len(), 4);
    assert_eq!(
        common::line_numbers(&python("SAFE-17", "services/aio.py", CLIENTS)),
        [7, 10, 13]
    );
    assert!(python("SAFE-17", "tests/test_client.py", EXEMPT_HTTP).is_empty());
}

#[test]
fn transport_tls_and_resource_rules_keep_their_severities() {
    common::assert_lines(&python("SAFE-19", "services/http.py", DISABLED_TLS), [3, 3], Error);
    let tls = "export const tlsOptions = { rejectUnauthorized: false };\n";
    common::assert_lines(&script("SAFE-19", "services/tls", "ts", tls), [1], Error);
    assert_eq!(
        common::line_numbers(&python("SAFE-19", "services/managed.py", EXIT_STACK)),
        [10]
    );
    assert!(python("SAFE-19", "services/factories.py", FACTORIES).is_empty());
    let mut found = python("SAFE-19", "services/bad_res.py", BAD_RESOURCES);
    found.extend(python("SAFE-19", "services/good_res.py", GOOD_RESOURCES));
    common::assert_lines(&found, [4, 7, 10, 13], Warning);
    common::assert_lines(&python("SAFE-19", "services/pool.py", ACQUIRE), [12, 14], Warning);
}

#[test]
fn transport_leaks_and_rust_overrides_are_scoped_to_production() {
    let http = "import aiohttp\nimport httpx\ndef leak_inside_open() -> object:\n    with open('cfg.txt') as f:\n        client = httpx.Client()\n        return client.base_url\ndef bad_ssl() -> object:\n    return aiohttp.TCPConnector(ssl=(False))\n";
    let non_http = "def fetch_task(tasks) -> object:\n    return tasks.get(verify=False)\n";
    let mut found = python("SAFE-19", "services/http_cases.py", http);
    found.extend(python("SAFE-19", "services/tasks.py", non_http));
    let mut lines = common::line_numbers(&found);
    lines.sort_unstable();
    assert_eq!(lines, [5, 8]);
    assert!(found.iter().all(|finding| finding.severity == Error));
    let test =
        "import httpx\ndef test_client() -> object:\n    client = httpx.Client(verify=False)\n    return client\n";
    assert!(python("SAFE-19", "tests/test_http.py", test).is_empty());
    common::assert_lines(&rust("SAFE-19", "src/tls.rs", RUST_TLS), [3, 4], Error);
    let tests = "#[cfg(test)]\nmod tests {\n    fn helper() { client.danger_accept_invalid_certs(true); }\n}\n#[test]\nfn tls_test() { client.danger_accept_invalid_hostnames(true); }\n";
    assert!(rust("SAFE-19", "src/tls.rs", tests).is_empty());
    assert!(
        rust(
            "SAFE-19",
            "tests/tls.rs",
            "fn helper() { client.danger_accept_invalid_certs(true); }\n"
        )
        .is_empty()
    );
}
