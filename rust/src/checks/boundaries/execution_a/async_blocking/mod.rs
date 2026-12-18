mod primitives;
mod python;
pub(super) mod scripts;

use std::sync::LazyLock;

use aho_corasick::AhoCorasick;
use rustc_hash::FxHashSet;
use tree_sitter::Node;

use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::is_async;
use crate::syntax::python_calls::EXTERNAL_CALLS;
use crate::syntax::python_scopes::ancestors;
use crate::syntax::{Language, ParsedFile, line_of};

const CHECK_ID: &str = "SAFE-7";
const SCRIPT_MODULE_HINTS: &[&str] = &["node:fs", "'fs", "\"fs", "child_process", "crypto", "zlib"];
const RUST_BLOCKING_HINTS: &[&str] = &["thread", "std", "reqwest", "Command"];
const RUST_IN_MEMORY_FS_CONSTRUCTORS: &[&str] = &["std::fs::DirBuilder::new", "std::fs::OpenOptions::new"];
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

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "Blocking Async Calls",
    summary: concat!(
        "Python blocking calls made directly in an async def: time.sleep, requests, synchronous httpx, urlopen, ",
        "subprocess, smtplib, socket.create_connection, psycopg2.connect, synchronous AI/DB/Redis/cloud SDK ",
        "constructors or calls, blocking thread primitives (threading.Lock/RLock.acquire, queue.Queue.get/put, ",
        "concurrent.futures.Future.result), CPU-blocking password hashing (bcrypt.hashpw/checkpw, ",
        "hashlib.pbkdf2_hmac/scrypt), and synchronous file I/O (open, pathlib Path read/write methods in non-test ",
        "files). Calls offloaded to a thread are exempt. JS/TS imported Node synchronous APIs (fs, child_process, ",
        "crypto, zlib) in async functions; nested synchronous callbacks are exempt. Rust thread sleep, std::fs, ",
        "reqwest::blocking, and std::process::Command::new calls in async functions/blocks; spawn_blocking and ",
        "nested synchronous closures are exempt."
    ),
    languages: CheckLanguages::All,
    run: check_async_blocking,
};

fn may_block_async(parsed: &ParsedFile) -> bool {
    match parsed.language {
        Language::Python => {
            parsed.has_kind("call")
                && PYTHON_BLOCKING_PATTERN
                    .as_ref()
                    .is_some_and(|pattern| pattern.is_match(&parsed.text))
        }
        language if language.is_script() => {
            parsed.text.contains("Sync")
                && parsed.text.contains("import")
                && SCRIPT_MODULE_HINTS.iter().any(|hint| parsed.text.contains(hint))
        }
        Language::Rust => {
            parsed.has_kind("call_expression") && RUST_BLOCKING_HINTS.iter().any(|hint| parsed.text.contains(hint))
        }
        _ => false,
    }
}

fn in_rust_async_scope(parsed: &ParsedFile, call: Node<'_>) -> bool {
    if ancestors(call).into_iter().any(|ancestor| {
        ancestor.kind() == "call_expression"
            && super::common::compact(parsed, ancestor.child_by_field_name("function"))
                .rsplit([':', '.'])
                .next()
                == Some("spawn_blocking")
    }) {
        return false;
    }
    for ancestor in ancestors(call) {
        match ancestor.kind() {
            "function_item" => return is_async(ancestor),
            "async_block" => return true,
            "closure_expression" => return false,
            _ => {}
        }
    }
    false
}

fn rust_blocking_finding(parsed: &ParsedFile, call: Node<'_>) -> Option<Finding> {
    let function = call.child_by_field_name("function")?;
    if function.kind() == "field_expression" {
        return None;
    }
    let raw = parsed.node_text(function);
    if !RUST_BLOCKING_HINTS.iter().any(|hint| raw.contains(*hint)) {
        return None;
    }
    let callee = super::common::compact(parsed, Some(function));
    let normalized = callee.trim_start_matches("::");
    let blocking = !RUST_IN_MEMORY_FS_CONSTRUCTORS.contains(&normalized)
        && (matches!(
            normalized,
            "std::thread::sleep" | "thread::sleep" | "std::process::Command::new"
        ) || normalized.starts_with("std::fs::")
            || normalized.starts_with("reqwest::blocking::"));
    if !blocking || super::common::rust_test_scope(parsed, call) || !in_rust_async_scope(parsed, call) {
        return None;
    }
    Some(super::common::check_finding!(
        parsed,
        line_of(call),
        Severity::Error,
        format!("'{callee}' blocks the async executor; await an async API or move the call into spawn_blocking"),
    ))
}

fn rust_blocking_findings(parsed: &ParsedFile) -> Vec<Finding> {
    parsed
        .nodes_of(&["call_expression"])
        .into_iter()
        .filter_map(|call| rust_blocking_finding(parsed, call))
        .collect()
}

pub fn check_async_blocking(parsed: &ParsedFile) -> Vec<Finding> {
    if !parsed.text.contains("async") || !may_block_async(parsed) {
        return Vec::new();
    }
    match parsed.language {
        Language::Python => python::python_blocking_findings(parsed),
        language if language.is_script() => scripts::script_blocking_findings(parsed),
        Language::Rust => rust_blocking_findings(parsed),
        _ => Vec::new(),
    }
}
