mod primitives;
mod python;
mod rust;
mod rust_runtime;
mod script_imports;
pub(crate) mod scripts;

#[cfg(test)]
mod rust_tests;
#[cfg(test)]
mod tests;

use std::sync::LazyLock;

use aho_corasick::AhoCorasick;
use rustc_hash::FxHashSet;

use crate::checks::definitions::{CheckLanguages, FileCheck, FileVisitor, FindingScope, NodeVisitor, VisitorFileCheck};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::Finding;
use crate::syntax::python_calls::EXTERNAL_CALLS;
use crate::syntax::{Language, ParsedFile};

const CHECK_ID: &str = "SAFE-7";
const PYTHON_KINDS: &[&str] = &["call"];
const CALL_EXPR_KINDS: &[&str] = &["call_expression"];
const SCRIPT_MODULE_HINTS: &[&str] = &["node:fs", "'fs", "\"fs", "child_process", "crypto", "zlib"];
const RUST_BLOCKING_HINTS: &[&str] = &["thread", "std", "reqwest", "Command", "tokio", "block_on"];
const SYNC_HTTPX_CALLS: &[&str] = &[
    "httpx.get",
    "httpx.post",
    "httpx.put",
    "httpx.patch",
    "httpx.delete",
    "httpx.head",
    "httpx.options",
    "httpx.request",
    "httpx.Client",
];
const SYNC_SDK_CALLS: &[&str] = &[
    "openai.OpenAI",
    "anthropic.Anthropic",
    "boto3.client",
    "boto3.resource",
    "redis.Redis",
    "redis.from_url",
    "pymongo.MongoClient",
    "sqlite3.connect",
    "sqlalchemy.create_engine",
    "qdrant_client.QdrantClient",
];
const HASH_CALLS: &[&str] = &[
    "bcrypt.hashpw",
    "bcrypt.checkpw",
    "hashlib.pbkdf2_hmac",
    "hashlib.scrypt",
];
const THREAD_CLASS_CALLS: &[&str] = &["threading.Lock.acquire", "threading.RLock.acquire"];
const EXTRA_BLOCKING_CALLS: &[&str] = &["time.sleep", "psycopg2.connect"];
const PREFILTER_EXTRAS: &[&str] = &["open(", "pathlib", "threading", "queue", "concurrent"];
pub const PYTHON_CALL_HINTS: &[&str] = &["open", "acquire", "get", "put", "result"];
pub const OFFLOAD_CALLS: &[&str] = &[
    "asyncio.to_thread",
    "anyio.to_thread.run_sync",
    "starlette.concurrency.run_in_threadpool",
    "fastapi.concurrency.run_in_threadpool",
];
pub const OFFLOAD_SUFFIXES: &[&str] = &[".run_in_executor", ".run_in_threadpool"];
pub const PATH_IO_METHODS: &[&str] = &["read_text", "read_bytes", "write_text", "write_bytes"];

pub static BLOCKING_CALLS: LazyLock<FxHashSet<&'static str>> = LazyLock::new(|| {
    let mut calls: FxHashSet<&'static str> = EXTERNAL_CALLS.iter().map(|(name, _)| *name).collect();
    calls.extend(SYNC_HTTPX_CALLS);
    calls.extend(SYNC_SDK_CALLS);
    calls.extend(HASH_CALLS);
    calls.extend(THREAD_CLASS_CALLS);
    calls.extend(EXTRA_BLOCKING_CALLS);
    calls
});
pub static BLOCKING_ROOTS: LazyLock<FxHashSet<&'static str>> = LazyLock::new(|| {
    BLOCKING_CALLS
        .iter()
        .map(|call| call.split('.').next().unwrap_or(""))
        .collect()
});
static PYTHON_BLOCKING_PATTERN: LazyLock<Option<AhoCorasick>> =
    LazyLock::new(|| AhoCorasick::new(BLOCKING_ROOTS.iter().copied().chain(PREFILTER_EXTRAS.iter().copied())).ok());
static RUST_BLOCKING_PATTERN: LazyLock<Option<AhoCorasick>> =
    LazyLock::new(|| AhoCorasick::new(RUST_BLOCKING_HINTS).ok());

pub const CHECK: VisitorFileCheck = VisitorFileCheck {
    check: FileCheck {
        check_id: CHECK_ID,
        anchor: FindingScope::Line,
        title: "Blocking Async Calls",
        summary: concat!(
            "Python blocking calls made directly in an async def: time.sleep, requests, synchronous httpx, urlopen, ",
            "subprocess, smtplib, socket.create_connection, psycopg2.connect, synchronous AI/DB/Redis/cloud SDK ",
            "constructors or calls, blocking thread primitives (threading.Lock/RLock.acquire, queue.Queue.get/put, ",
            "concurrent.futures.Future.result), CPU-blocking password hashing (bcrypt.hashpw/checkpw, ",
            "hashlib.pbkdf2_hmac/scrypt), and synchronous file I/O (open, pathlib Path read/write methods in non-test ",
            "files). Calls offloaded to a thread are exempt. JS/TS imported Node synchronous APIs (fs, child_process, ",
            "crypto, zlib) in async functions; nested synchronous callbacks are exempt. Rust std::thread::sleep, ",
            "std::fs, reqwest::blocking, std::process::Command::new, Tokio runtime creation, and block_on calls ",
            "(including imported aliases and grouped uses, respecting shadowing) in async functions/blocks; ",
            "spawn_blocking, nested synchronous closures, in-memory fs builders, and test/support scopes are exempt."
        ),
        languages: CheckLanguages::All,
        run: check_async_blocking,
    },
    visitor: NodeVisitor::Stateful {
        kinds: visitor_kinds,
        start: start_visitor,
    },
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::production(
    "src/blocking.rs",
    include_str!("tests/fixtures/rust_blocking_calls_in_async_scopes_are_errors_source.txt"),
));

fn visitor_kinds(language: Language) -> &'static [&'static str] {
    match language {
        Language::Python => PYTHON_KINDS,
        language if language.is_script() => CALL_EXPR_KINDS,
        Language::Rust => CALL_EXPR_KINDS,
        _ => &[],
    }
}

fn may_block_async(parsed: &ParsedFile) -> bool {
    match parsed.language {
        Language::Python => PYTHON_BLOCKING_PATTERN
            .as_ref()
            .is_some_and(|pattern| pattern.is_match(&parsed.text)),
        language if language.is_script() => {
            parsed.text.contains("Sync")
                && parsed.text.contains("import")
                && SCRIPT_MODULE_HINTS.iter().any(|hint| parsed.text.contains(hint))
        }
        Language::Rust => RUST_BLOCKING_PATTERN
            .as_ref()
            .is_some_and(|pattern| pattern.is_match(parsed.bytes())),
        _ => false,
    }
}

fn start_visitor<'a>(parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    if !parsed.text.contains("async") || !may_block_async(parsed) {
        return None;
    }
    match parsed.language {
        Language::Python => python::start_python_visitor(parsed),
        language if language.is_script() => scripts::start_script_visitor(parsed),
        Language::Rust => rust::start_rust_visitor(parsed),
        _ => None,
    }
}

pub fn check_async_blocking(parsed: &ParsedFile) -> Vec<Finding> {
    CHECK.visitor.run(parsed)
}
