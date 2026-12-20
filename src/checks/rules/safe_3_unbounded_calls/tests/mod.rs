use super::check_unbounded_calls;
use crate::checks::boundaries::execution_a::common;
use crate::reports::findings::Finding;
use crate::reports::findings::Severity::{Error, Warning};

const PYTHON_CALLS: &str = include_str!("../fixtures/python_calls_without_timeout_are_errors_source.txt");
const ALIASES: &str = include_str!("../fixtures/python_imports_resolve_aliases_and_nested_imports_source.txt");
const SERVER: &str = include_str!("../fixtures/server_side_fetch_and_axios_are_warnings_source.txt");
const SDK_CLIENTS: &str =
    include_str!("../fixtures/sdk_clients_redis_and_asyncpg_require_timeouts_unless_splatted_source.txt");
const REDIS_URL: &str = include_str!("../fixtures/redis_url_timeout_and_positional_none_are_handled_py_source.txt");
const RUST_TESTS: &str = include_str!("../fixtures/rust_reqwest_tests_source.txt");

fn python(path: &str, source: &str) -> Vec<Finding> {
    common::run_python(check_unbounded_calls, path, source)
}

fn rust(path: &str, source: &str) -> Vec<Finding> {
    common::run_rust(check_unbounded_calls, path, source)
}

fn script(stem: &str, extension: &str, source: &str) -> Vec<Finding> {
    common::run_script(check_unbounded_calls, stem, extension, source)
}

#[test]
fn python_calls_and_aliases_without_timeout_are_errors() {
    let found = python("sync.py", PYTHON_CALLS);
    common::assert_lines(&found, [5, 7, 9, 10], Error);
    assert_eq!(
        found[0].message,
        "'requests.get' runs without a timeout or deadline; pass timeout=<seconds> sized to the operation's latency budget"
    );
    let found = python("bindings.py", ALIASES);
    common::assert_lines(&found, [8, 14, 15, 16, 17, 18, 19, 20], Error);
    assert_eq!(
        found[1].message,
        "'net.get' runs without a timeout or deadline; pass timeout=<seconds> sized to the operation's latency budget"
    );
}

#[test]
fn server_side_fetch_and_axios_are_warnings() {
    common::assert_lines(&script("scripts/sync", "ts", SERVER), [2, 7, 9], Warning);
}

#[test]
fn browser_markers_exempt_scripts() {
    for marker in [
        "\"use client\";\n",
        "import { useEffect } from \"react\";\n",
        "import { ref } from \"vue\";\n",
        "const orderBadge = <span>{order.number}</span>;\n",
    ] {
        let source =
            format!("{marker}import axios from \"axios\";\nawait fetch(url);\nawait axios.post(url, order);\n");
        assert!(script("orders", "tsx", &source).is_empty(), "{marker}");
    }
}

#[test]
fn python_bounds_cover_interactive_launchers_and_http_clients() {
    let interactive = "import os\nimport subprocess\nsubprocess.run([os.environ.get(\"EDITOR\", \"vi\"), path], check=False)\nsubprocess.run([\"less\", path])\nsubprocess.run([os.environ[\"EDITOR\"], path], capture_output=True)\n";
    common::assert_lines(&python("editing.py", interactive), [5], Error);
    let http = "import httpx\nhttpx.get(url)\nhttpx.Client()\nhttpx.AsyncClient()\nhttpx.get(url, timeout=None)\nhttpx.Client(timeout=None)\nhttpx.AsyncClient(timeout=None)\nclient.post(url, timeout=None)\nclient.post(url, timeout=5)\nclient.get(url)\n";
    common::assert_lines(&python("http_clients.py", http), [5, 6, 7, 8], Error);
}

#[test]
fn sdk_redis_and_asyncpg_bounds_are_enforced() {
    common::assert_lines(
        &python("clients.py", SDK_CLIENTS),
        [8, 10, 12, 14, 16, 18, 19, 21, 23],
        Error,
    );
    common::assert_lines(&python("net.py", REDIS_URL), [8, 9], Error);
    let queue = "def take(queue):\n    return queue.get(timeout=None)\n";
    assert!(python("queue_ops.py", queue).is_empty());
}

#[test]
fn axios_defaults_only_exempt_axios_calls() {
    let source = "import axios from \"axios\";\naxios.defaults.timeout = 5000;\nawait axios.get(url);\nawait fetch(url);\nawait fetch(url, /* options */ { method: 'POST' });\nawait fetch(url, // trailing comment\n);\n";
    common::assert_lines(&script("net", "ts", source), [4, 5, 6], Warning);
}

#[test]
fn rust_reqwest_calls_require_configured_non_test_clients() {
    let source = "fn production(url: &str) {\n    let _ = reqwest::Client::new();\n    reqwest::get(url).await;\n    reqwest::blocking::get(url);\n    let _ = reqwest::blocking::Client::new();\n    let _ = reqwest::Client::builder().timeout(duration).build();\n}\n";
    common::assert_lines(&rust("src/client.rs", source), [2, 3, 4, 5], Error);
    assert!(rust("src/client.rs", RUST_TESTS).is_empty());
    assert!(rust("tests/client.rs", "fn helper() { reqwest::get(url); }\n").is_empty());
}
