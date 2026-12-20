use super::check_async_blocking;
use super::scripts::{SYNC_FS_METHODS, script_method_matches};
use crate::checks::boundaries::execution_a::common;
use crate::reports::findings::{Finding, Severity};

const BLOCKING: &str = include_str!("fixtures/blocking_calls_in_async_functions_are_errors_source.txt");
const SDKS: &str = include_str!("fixtures/sync_sdks_inside_async_def_are_flagged_source.txt");
const PRIMITIVES: &str = include_str!("fixtures/thread_primitives_file_io_and_hashing_are_flagged_source.txt");
const RUST_BLOCKING: &str = include_str!("fixtures/rust_blocking_calls_in_async_scopes_are_errors_source.txt");
const IMPORTED_IO: &str = include_str!("fixtures/imported_sync_io_blocks_async_functions_source.txt");
const CLIENTS: &str = include_str!("fixtures/client_bindings_are_lexical_source.txt");
const NODE_CALLS: &str = include_str!("fixtures/sync_child_process_crypto_and_zlib_are_flagged_source.txt");

fn py(path: &str, source: &str) -> Vec<Finding> {
    common::run_python(check_async_blocking, path, source)
}

fn rs(path: &str, source: &str) -> Vec<Finding> {
    common::run_rust(check_async_blocking, path, source)
}

fn js(extension: &str, source: &str) -> Vec<Finding> {
    common::run_script(check_async_blocking, "services/files", extension, source)
}

#[test]
fn python_blocking_fixtures_are_errors() {
    let found = py("rates.py", BLOCKING);
    common::assert_lines(&found, [8, 9, 10], Severity::Error);
    assert_eq!(
        found[0].message,
        "'clock.sleep' blocks the event loop inside async function 'refresh_rates'; await an async API, or offload the call with asyncio.to_thread"
    );
    for (path, source, lines) in [
        ("services/sdks.py", SDKS, 11..=20),
        ("services/ops.py", PRIMITIVES, 11..=21),
    ] {
        common::assert_lines(&py(path, source), lines, Severity::Error);
    }
}

#[test]
fn python_aliases_offloads_and_test_io_keep_their_exemptions() {
    let unimported = "async def refresh_rates(requests):\n    requests.get(url)\n    sleep(1)\n";
    assert!(py("rates.py", unimported).is_empty());
    let httpx = "import httpx\nasync def bad(url: str) -> object:\n    return httpx.get(url, timeout=5)\nasync def good(url: str) -> object:\n    async with httpx.AsyncClient() as client:\n        return await client.get(url, timeout=5)\n";
    common::assert_lines(&py("services/net.py", httpx), [3], Severity::Error);
    let clean = "import asyncio\nfrom pathlib import Path\nasync def clean() -> None:\n    lock = asyncio.Lock()\n    q = asyncio.Queue()\n    await lock.acquire()\n    await q.get()\n";
    assert!(py("services/clean.py", clean).is_empty());
    let test_io =
        "from pathlib import Path\nasync def helper(p: Path) -> str:\n    open('a.txt')\n    return p.read_text()\n";
    assert!(py("tests/test_helper.py", test_io).is_empty());
    let unicode_alias = "from time import sleep as pause_é\nasync def work() -> None:\n    pause_é(1)\n";
    common::assert_lines(&py("services/net.py", unicode_alias), [3], Severity::Error);
}

#[test]
fn rust_blocking_calls_are_scoped_to_async_production_code() {
    common::assert_lines(&rs("src/work.rs", RUST_BLOCKING), [2, 3, 4, 5, 6, 12], Severity::Error);
    let tests = "#[cfg(test)]\nmod tests {\n    async fn helper() { std::thread::sleep(duration); }\n}\n#[tokio::test]\nasync fn async_test() { std::fs::read(path); }\n";
    assert!(rs("src/work.rs", tests).is_empty());
    assert!(rs("tests/work.rs", "async fn helper() { reqwest::blocking::get(url); }\n").is_empty());
}

#[test]
fn script_blocking_fixtures_match_in_every_script_language() {
    for (source, expected) in [
        (IMPORTED_IO, vec![4, 5]),
        (CLIENTS, vec![3, 5, 12]),
        (NODE_CALLS, (5..=12).collect()),
    ] {
        for extension in ["js", "ts", "tsx"] {
            assert_eq!(common::line_numbers(&js(extension, source)), expected, "{extension}");
        }
    }
}

#[test]
fn script_functions_bindings_and_import_shapes_keep_their_meaning() {
    let generators = "import fs from 'node:fs';\nexport async function outer() {\n  const syncGen = function* () {\n    yield fs.readFileSync('a.txt', 'utf8');\n  };\n  const asyncGen = async function* () {\n    yield fs.readFileSync('b.txt', 'utf8');\n  };\n  return [syncGen, asyncGen];\n}\n";
    assert_eq!(common::line_numbers(&js("ts", generators)), [7]);
    let arrows = "import * as files from 'node:fs';\nimport * as promises from 'node:fs/promises';\nconst load = async () => files.readFileSync('data');\nclass Store {\n  async load() { files.readFileSync('data'); promises.readFile('data'); }\n}\n";
    common::assert_lines(&js("ts", arrows), [3, 5], Severity::Error);
    let masked = "import fs from 'node:fs';\nfunction sibling() { var fs = fake; return fs; }\nasync function load() { fs.readFileSync('data'); }\nasync function local() { if (enabled) { var fs = fake; } fs.readFileSync('data'); }\n";
    assert_eq!(common::line_numbers(&js("ts", masked)), [3]);
}

#[test]
fn script_method_matching_and_duplicate_locals_are_stable() {
    assert!(script_method_matches(
        "node:fs/default",
        "readFileSync",
        SYNC_FS_METHODS
    ));
    assert!(script_method_matches("node:fs/readFileSync", "", SYNC_FS_METHODS));
    assert!(!script_method_matches(
        "node:fs/readFileSync",
        "readFileSync",
        SYNC_FS_METHODS
    ));
    assert!(script_method_matches("fs/default/readFileSync", "", SYNC_FS_METHODS));
    assert!(!script_method_matches("fs/extra/readFileSync", "", SYNC_FS_METHODS));
    let named = "import { readFileSync } from 'node:fs';\nasync function load() {\n  readFileSync('data');\n  readFileSync.readFileSync('data');\n}\n";
    assert_eq!(common::line_numbers(&js("ts", named)), [3]);
    let overridden =
        "import fs from 'node:fs';\nimport fs from 'other';\nasync function load() { fs.readFileSync('data'); }\n";
    assert!(js("ts", overridden).is_empty());
    let restored =
        "import fs from 'other';\nimport fs from 'node:fs';\nasync function load() { fs.readFileSync('data'); }\n";
    assert_eq!(js("ts", restored).len(), 1);
}
