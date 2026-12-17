//! SAFE-7: blocking calls inside async functions.

use std::sync::LazyLock;

use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use super::common::{self, Bindings, compact};
use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::clients::script_calls::{
    DECLARATION_FIELDS, SCOPE_PARAM_FIELDS, ScriptScopes, bound_names, declaration_names, function_var_names,
    script_bindings,
};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::{function_name, is_async, owned_nodes};
use crate::syntax::python_calls::EXTERNAL_CALLS;
use crate::syntax::python_scopes::ancestors;
use crate::syntax::{FUNCTION_KINDS, Language, NESTED_SCOPE_KINDS, ParsedFile, line_of, named_children};

const CHECK_ID: &str = "SAFE-7";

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
const OFFLOAD_CALLS: &[&str] = &[
    "asyncio.to_thread",
    "anyio.to_thread.run_sync",
    "starlette.concurrency.run_in_threadpool",
    "fastapi.concurrency.run_in_threadpool",
];
const OFFLOAD_SUFFIXES: &[&str] = &[".run_in_executor", ".run_in_threadpool"];
const PATH_IO_METHODS: &[&str] = &["read_text", "read_bytes", "write_text", "write_bytes"];
const LOCK_TARGETS: &[&str] = &[
    "threading.Lock",
    "threading.RLock",
    "threading.Semaphore",
    "threading.BoundedSemaphore",
];
const QUEUE_TARGETS: &[&str] = &[
    "queue.Queue",
    "queue.LifoQueue",
    "queue.PriorityQueue",
    "queue.SimpleQueue",
];
const FUTURE_TARGETS: &[&str] = &["concurrent.futures.Future", "concurrent.futures._base.Future"];
const SCOPE_BREAK: &[&str] = &["function_definition", "lambda", "class_definition"];

const SYNC_FS_METHODS: &[&str] = &[
    "readFileSync",
    "writeFileSync",
    "appendFileSync",
    "readdirSync",
    "statSync",
    "lstatSync",
    "accessSync",
    "existsSync",
    "unlinkSync",
    "mkdirSync",
    "rmSync",
    "renameSync",
    "copyFileSync",
    "openSync",
    "closeSync",
    "readSync",
    "writeSync",
    "realpathSync",
    "readlinkSync",
    "fsyncSync",
];
const SYNC_CHILD_PROCESS_METHODS: &[&str] = &["execSync", "spawnSync", "execFileSync"];
const SYNC_CRYPTO_METHODS: &[&str] = &["pbkdf2Sync", "scryptSync"];
const SYNC_ZLIB_METHODS: &[&str] = &["gzipSync", "gunzipSync", "deflateSync", "inflateSync"];
const SCRIPT_MODULE_HINTS: &[&str] = &["fs", "child_process", "crypto", "zlib"];
const SCRIPT_FUNCTION_KINDS: &[&str] = &[
    "function_definition",
    "function_declaration",
    "generator_function_declaration",
    "method_definition",
    "lambda",
    "arrow_function",
    "function_expression",
    "generator_function",
];

static BLOCKING_CALLS: LazyLock<FxHashSet<&'static str>> = LazyLock::new(|| {
    let mut calls: FxHashSet<&'static str> = EXTERNAL_CALLS.iter().map(|(name, _)| *name).collect();
    calls.extend(SYNC_HTTPX_CALLS);
    calls.extend(SYNC_SDK_CALLS);
    calls.extend(HASH_CALLS);
    calls.extend(THREAD_CLASS_CALLS);
    calls.extend(EXTRA_BLOCKING_CALLS);
    calls
});
static BLOCKING_ROOTS: LazyLock<FxHashSet<&'static str>> = LazyLock::new(|| {
    BLOCKING_CALLS
        .iter()
        .map(|call| call.split('.').next().unwrap_or(""))
        .collect()
});

#[derive(Clone, Default)]
struct Primitives {
    locks: FxHashSet<String>,
    queues: FxHashSet<String>,
    futures: FxHashSet<String>,
}

impl Primitives {
    fn merge(&self, other: &Self) -> Self {
        Self {
            locks: self.locks.union(&other.locks).cloned().collect(),
            queues: self.queues.union(&other.queues).cloned().collect(),
            futures: self.futures.union(&other.futures).cloned().collect(),
        }
    }
}

#[inline]
fn sync_methods(module: &str) -> Option<&'static [&'static str]> {
    match module {
        "fs" | "node:fs" => Some(SYNC_FS_METHODS),
        "child_process" | "node:child_process" => Some(SYNC_CHILD_PROCESS_METHODS),
        "crypto" | "node:crypto" => Some(SYNC_CRYPTO_METHODS),
        "zlib" | "node:zlib" => Some(SYNC_ZLIB_METHODS),
        _ => None,
    }
}

fn may_block_python(parsed: &ParsedFile) -> bool {
    parsed.text.contains("async")
        && parsed.has_kind("call")
        && (BLOCKING_ROOTS.iter().any(|root| parsed.text.contains(root))
            || PREFILTER_EXTRAS.iter().any(|token| parsed.text.contains(token)))
}

fn is_offload(parsed: &ParsedFile, call: Node<'_>, bindings: &Bindings) -> bool {
    let callee = compact(parsed, call.child_by_field_name("function"));
    callee == "run_in_threadpool"
        || OFFLOAD_SUFFIXES.iter().any(|suffix| callee.ends_with(suffix))
        || common::qualified(&callee, bindings).is_some_and(|qualified| OFFLOAD_CALLS.contains(&qualified.as_str()))
}

fn blocking_scope<'a>(parsed: &ParsedFile, call: Node<'a>, bindings: &Bindings) -> Option<Node<'a>> {
    let mut child = call;
    for parent in ancestors(call) {
        if NESTED_SCOPE_KINDS.contains(&parent.kind()) {
            return (is_async(parent) && parent.child_by_field_name("body") == Some(child)).then_some(parent);
        }
        if parent.kind() == "call" && is_offload(parsed, parent, bindings) {
            return None;
        }
        child = parent;
    }
    None
}

fn classify_target(target: &str, primitives: &mut Primitives, name: &str) {
    if LOCK_TARGETS.contains(&target) {
        primitives.locks.insert(name.to_string());
    } else if QUEUE_TARGETS.contains(&target) {
        primitives.queues.insert(name.to_string());
    } else if FUTURE_TARGETS.contains(&target) {
        primitives.futures.insert(name.to_string());
    }
}

fn record_binding(
    parsed: &ParsedFile,
    name: &str,
    type_node: Option<Node<'_>>,
    rhs: Option<Node<'_>>,
    bindings: &Bindings,
    primitives: &mut Primitives,
) {
    if let Some(type_node) = type_node {
        let raw_type = compact(parsed, Some(type_node));
        let raw_type = raw_type.split('[').next().unwrap_or("");
        if let Some(resolved) = common::qualified(raw_type, bindings) {
            classify_target(&resolved, primitives, name);
        }
    }
    if let Some(rhs) = rhs
        && rhs.kind() == "call"
    {
        let raw_call = compact(parsed, rhs.child_by_field_name("function"));
        if let Some(resolved) = common::qualified(&raw_call, bindings) {
            classify_target(&resolved, primitives, name);
        }
    }
}

fn param_name(parsed: &ParsedFile, param: Node<'_>) -> Option<String> {
    if let Some(name) = param.child_by_field_name("name") {
        return Some(parsed.node_text(name).to_string());
    }
    if param.kind() == "typed_parameter" {
        return named_children(param)
            .into_iter()
            .find(|child| child.kind() == "identifier")
            .map(|child| parsed.node_text(child).to_string());
    }
    None
}

fn collect_primitives(parsed: &ParsedFile, scope: Node<'_>, bindings: &Bindings) -> Primitives {
    let mut primitives = Primitives::default();
    if let Some(params) = scope.child_by_field_name("parameters") {
        for param in named_children(params) {
            if let Some(name) = param_name(parsed, param) {
                record_binding(
                    parsed,
                    &name,
                    param.child_by_field_name("type"),
                    None,
                    bindings,
                    &mut primitives,
                );
            }
        }
    }
    let body = if scope.kind() == "function_definition" {
        scope.child_by_field_name("body")
    } else {
        Some(scope)
    };
    let Some(body) = body else {
        return primitives;
    };
    for node in owned_nodes(body, SCOPE_BREAK) {
        if node.kind() != "assignment" {
            continue;
        }
        let Some(left) = node.child_by_field_name("left") else {
            continue;
        };
        if left.kind() != "identifier" {
            continue;
        }
        record_binding(
            parsed,
            parsed.node_text(left),
            node.child_by_field_name("type"),
            node.child_by_field_name("right"),
            bindings,
            &mut primitives,
        );
    }
    primitives
}

fn is_nonblocking_queue_call(parsed: &ParsedFile, call: Node<'_>) -> bool {
    let Some(arguments) = call.child_by_field_name("arguments") else {
        return false;
    };
    named_children(arguments).into_iter().any(|argument| {
        argument.kind() == "keyword_argument"
            && common::text(parsed, argument.child_by_field_name("name")) == "block"
            && common::text(parsed, argument.child_by_field_name("value")) == "False"
    })
}

fn is_blocking_primitive(parsed: &ParsedFile, call: Node<'_>, callee: &str, primitives: &Primitives) -> bool {
    let Some((receiver, method)) = callee.rsplit_once('.') else {
        return false;
    };
    if method == "acquire" && primitives.locks.contains(receiver) {
        return true;
    }
    if matches!(method, "get" | "put") && primitives.queues.contains(receiver) {
        return !is_nonblocking_queue_call(parsed, call);
    }
    method == "result" && primitives.futures.contains(receiver)
}

fn is_sync_file_io(parsed: &ParsedFile, callee: &str, bindings: &Bindings, has_pathlib: bool) -> bool {
    if parsed.is_test || parsed.pure_path().file_name().is_some_and(|name| name == "__main__.py") {
        return false;
    }
    if callee == "open" {
        return bindings.get("open").is_none_or(|target| target == "builtins.open");
    }
    let (_, method) = match callee.rsplit_once('.') {
        Some(parts) => parts,
        None => return false,
    };
    has_pathlib && PATH_IO_METHODS.contains(&method)
}

fn scope_primitives(
    parsed: &ParsedFile,
    scope: Node<'_>,
    bindings: &Bindings,
    base: &Primitives,
    cache: &mut FxHashMap<usize, Primitives>,
) -> Primitives {
    if let Some(found) = cache.get(&scope.id()) {
        return found.clone();
    }
    let found = base.merge(&collect_primitives(parsed, scope, bindings));
    cache.insert(scope.id(), found.clone());
    found
}

fn python_blocking_findings(parsed: &ParsedFile) -> Vec<Finding> {
    if !parsed.nodes_of(&["function_definition"]).into_iter().any(is_async) {
        return Vec::new();
    }
    let bindings = common::python_bindings(parsed);
    let blocking: Bindings = bindings
        .iter()
        .filter(|(_, target)| BLOCKING_ROOTS.contains(target.split('.').next().unwrap_or("")))
        .map(|(name, target)| (name.clone(), target.clone()))
        .collect();
    let has_pathlib = bindings
        .values()
        .any(|target| target.split('.').next().unwrap_or("") == "pathlib");
    let base = collect_primitives(parsed, parsed.root(), &bindings);
    let mut cache: FxHashMap<usize, Primitives> = FxHashMap::default();
    let mut findings: Vec<(Node<'_>, Finding)> = Vec::new();
    for call in parsed.nodes_of(&["call"]) {
        let callee = compact(parsed, call.child_by_field_name("function"));
        let Some(scope) = blocking_scope(parsed, call, &bindings) else {
            continue;
        };
        let primitives = scope_primitives(parsed, scope, &bindings, &base, &mut cache);
        let is_hit = common::qualified(&callee, &blocking)
            .is_some_and(|qualified| BLOCKING_CALLS.contains(qualified.as_str()))
            || is_blocking_primitive(parsed, call, &callee, &primitives)
            || is_sync_file_io(parsed, &callee, &bindings, has_pathlib);
        if !is_hit {
            continue;
        }
        let message = format!(
            "'{callee}' blocks the event loop inside async function '{}'; await an async API, or offload the call with asyncio.to_thread",
            function_name(&parsed.text, scope)
        );
        findings.push((
            call,
            common::finding(parsed, CHECK_ID, line_of(call), Severity::Error, message),
        ));
    }
    findings.sort_by_key(|(node, finding)| (finding.line, std::cmp::Reverse(node.end_byte()), node.start_byte()));
    findings.into_iter().map(|(_, finding)| finding).collect()
}

fn enclosing_script_function(node: Node<'_>) -> Option<Node<'_>> {
    let mut scope = node.parent();
    while let Some(current) = scope {
        if SCRIPT_FUNCTION_KINDS.contains(&current.kind()) {
            return Some(current);
        }
        scope = current.parent();
    }
    None
}

fn is_script_async(function: Option<Node<'_>>) -> bool {
    function.is_some_and(|function| {
        (0..function.child_count()).any(|index| function.child(index).is_some_and(|child| child.kind() == "async"))
    })
}

fn possible_shadowing(parsed: &ParsedFile, names: &FxHashSet<String>) -> FxHashSet<String> {
    let mut shadowed = FxHashSet::default();
    for (kind, _) in DECLARATION_FIELDS {
        for node in parsed.nodes_of(&[kind]) {
            shadowed.extend(
                declaration_names(parsed, node, false)
                    .into_iter()
                    .filter(|name| names.contains(name)),
            );
        }
    }
    for (kind, field) in SCOPE_PARAM_FIELDS {
        for node in parsed.nodes_of(&[kind]) {
            shadowed.extend(
                bound_names(parsed, node.child_by_field_name(field))
                    .into_iter()
                    .filter(|name| names.contains(name)),
            );
            shadowed.extend(
                function_var_names(parsed, node)
                    .into_iter()
                    .filter(|name| names.contains(name)),
            );
        }
    }
    for kind in FUNCTION_KINDS {
        for node in parsed.nodes_of(&[kind]) {
            let params = node
                .child_by_field_name("parameters")
                .or_else(|| node.child_by_field_name("parameter"));
            shadowed.extend(
                bound_names(parsed, params)
                    .into_iter()
                    .filter(|name| names.contains(name)),
            );
        }
    }
    shadowed
}

fn script_blocking_findings(parsed: &ParsedFile) -> Vec<Finding> {
    let bindings: FxHashMap<String, String> = script_bindings(parsed)
        .into_iter()
        .filter(|(_, target)| sync_methods(target.split('/').next().unwrap_or("")).is_some())
        .collect();
    if bindings.is_empty() {
        return Vec::new();
    }
    let mut candidates: Vec<(Node<'_>, String, bool)> = Vec::new();
    for call in parsed.nodes_of(&["call_expression"]) {
        let raw = common::text(parsed, call.child_by_field_name("function"));
        let (head, tail) = raw.split_once('.').unwrap_or((raw, ""));
        let Some(target) = bindings.get(head) else {
            continue;
        };
        let module = target.split('/').next().unwrap_or("");
        let Some(methods) = sync_methods(module) else {
            continue;
        };
        let qualified = if tail.is_empty() {
            target.clone()
        } else {
            format!("{target}/{}", tail.replace('.', "/"))
        };
        let normalized = qualified.replace("/default/", "/");
        let method = normalized.split_once('/').map(|(_, rest)| rest).unwrap_or("");
        if methods.contains(&method) && is_script_async(enclosing_script_function(call)) {
            candidates.push((call, head.to_string(), module == "fs" || module == "node:fs"));
        }
    }
    if candidates.is_empty() {
        return Vec::new();
    }
    let names: FxHashSet<String> = candidates.iter().map(|(_, head, _)| head.clone()).collect();
    let possible = possible_shadowing(parsed, &names);
    let mut scopes: ScriptScopes = ScriptScopes::new();
    let mut findings = Vec::new();
    for (call, head, is_fs) in candidates {
        if !possible.contains(&head) || !scopes.is_shadowed(parsed, call, &head, false) {
            let fix = if is_fs {
                "await a Node fs/promises API"
            } else {
                "await an async Node API"
            };
            findings.push(common::finding(
                parsed,
                CHECK_ID,
                line_of(call),
                Severity::Error,
                format!(
                    "'{}' blocks the event loop inside an async function; {fix}",
                    compact(parsed, call.child_by_field_name("function"))
                ),
            ));
        }
    }
    findings
}

fn may_block_async(parsed: &ParsedFile) -> bool {
    match parsed.language {
        Language::Python => may_block_python(parsed),
        language if language.is_script() => {
            parsed.text.contains("Sync")
                && parsed.text.contains("async")
                && SCRIPT_MODULE_HINTS.iter().any(|hint| parsed.text.contains(hint))
        }
        _ => false,
    }
}

pub fn check_async_blocking(parsed: &ParsedFile) -> Vec<Finding> {
    if !may_block_async(parsed) {
        return Vec::new();
    }
    match parsed.language {
        Language::Python => python_blocking_findings(parsed),
        language if language.is_script() => script_blocking_findings(parsed),
        _ => Vec::new(),
    }
}

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "Blocking Async Calls",
    summary: "Python blocking calls made directly in an async def: time.sleep, requests, synchronous httpx, urlopen, subprocess, smtplib, socket.create_connection, psycopg2.connect, synchronous AI/DB/Redis/cloud SDK constructors or calls, blocking thread primitives (threading.Lock/RLock.acquire, queue.Queue.get/put, concurrent.futures.Future.result), CPU-blocking password hashing (bcrypt.hashpw/checkpw, hashlib.pbkdf2_hmac/scrypt), and synchronous file I/O (open, pathlib Path read/write methods in non-test files). Calls offloaded to a thread are exempt. JS/TS imported Node synchronous APIs (fs, child_process, crypto, zlib) in async functions; nested synchronous callbacks are exempt.",
    languages: CheckLanguages::All,
    run: check_async_blocking,
};

#[cfg(test)]
mod tests {
    use super::*;

    fn findings(path: &str, source: &str) -> Vec<Finding> {
        check_async_blocking(&common::parse(path, Language::Python, source))
    }

    fn script_findings(extension: &str, source: &str) -> Vec<Finding> {
        let language = match extension {
            "js" => Language::JavaScript,
            "tsx" => Language::Tsx,
            _ => Language::TypeScript,
        };
        check_async_blocking(&common::parse(&format!("services/files.{extension}"), language, source))
    }

    #[test]
    fn blocking_calls_in_async_functions_are_errors() {
        let source = "import asyncio\nimport time as clock\nfrom subprocess import run\nimport requests\n\n\nasync def refresh_rates(loop):\n    clock.sleep(1)\n    run([\"git\", \"status\"], timeout=5)\n    requests.get(url, timeout=3)\n    await asyncio.sleep(1)\n    await asyncio.to_thread(run, [\"git\", \"status\"])\n    await asyncio.to_thread(lambda: requests.get(url, timeout=3))\n    await loop.run_in_executor(None, requests.get(url, timeout=3))\n\n    def fetch_in_thread():\n        return requests.get(url, timeout=3)\n\n    return [lambda: clock.sleep(1), fetch_in_thread]\n\n\ndef refresh_rates_in_thread():\n    clock.sleep(1)\n    requests.get(url, timeout=3)\n";
        let found = findings("rates.py", source);
        assert_eq!(
            found
                .iter()
                .map(|finding| (finding.line, finding.severity))
                .collect::<Vec<_>>(),
            [(8, Severity::Error), (9, Severity::Error), (10, Severity::Error)]
        );
        assert_eq!(
            found[0].message,
            "'clock.sleep' blocks the event loop inside async function 'refresh_rates'; await an async API, or offload the call with asyncio.to_thread"
        );
    }

    #[test]
    fn unimported_names_are_not_resolved() {
        let source = "async def refresh_rates(requests):\n    requests.get(url)\n    sleep(1)\n";
        assert!(findings("rates.py", source).is_empty());
    }

    #[test]
    fn sync_httpx_is_flagged_and_async_client_is_allowed() {
        let source = "import httpx\nasync def bad(url: str) -> object:\n    return httpx.get(url, timeout=5)\nasync def good(url: str) -> object:\n    async with httpx.AsyncClient() as client:\n        return await client.get(url, timeout=5)\n";
        assert_eq!(
            findings("services/net.py", source)
                .iter()
                .map(|finding| (finding.line, finding.severity))
                .collect::<Vec<_>>(),
            [(3, Severity::Error)]
        );
    }

    #[test]
    fn sync_sdks_inside_async_def_are_flagged() {
        let source = "import asyncio\nimport anthropic\nimport boto3\nimport openai\nimport pymongo\nimport qdrant_client\nimport redis\nimport sqlalchemy\nimport sqlite3\nasync def bad() -> None:\n    openai.OpenAI(timeout=5)\n    anthropic.Anthropic(timeout=5)\n    boto3.client('s3')\n    boto3.resource('dynamodb')\n    redis.Redis(socket_timeout=5)\n    redis.from_url('redis://localhost', socket_timeout=5)\n    pymongo.MongoClient()\n    sqlite3.connect(':memory:')\n    sqlalchemy.create_engine('sqlite://')\n    qdrant_client.QdrantClient()\nasync def good() -> None:\n    openai.AsyncOpenAI(timeout=5)\n    anthropic.AsyncAnthropic(timeout=5)\n    await asyncio.to_thread(sqlite3.connect, ':memory:')\n";
        let expected: Vec<(usize, Severity)> = (11..=20).map(|line| (line, Severity::Error)).collect();
        assert_eq!(
            findings("services/sdks.py", source)
                .iter()
                .map(|finding| (finding.line, finding.severity))
                .collect::<Vec<_>>(),
            expected
        );
    }

    #[test]
    fn thread_primitives_file_io_and_hashing_are_flagged() {
        let source = "import asyncio\nimport bcrypt\nimport concurrent.futures\nimport hashlib\nimport queue\nimport threading\nfrom pathlib import Path\nLOCK = threading.Lock()\nQ = queue.Queue()\nasync def bad(fut: concurrent.futures.Future[int], p: Path) -> None:\n    LOCK.acquire()\n    Q.get()\n    Q.put(1)\n    fut.result()\n    open('a.txt')\n    p.read_text()\n    p.write_bytes(b'x')\n    bcrypt.hashpw(b'p', b's')\n    bcrypt.checkpw(b'p', b'h')\n    hashlib.pbkdf2_hmac('sha256', b'p', b's', 100)\n    hashlib.scrypt(b'p', salt=b's', n=16, r=8, p=1)\nasync def good(p: Path) -> None:\n    Q.get(block=False)\n    await asyncio.to_thread(p.read_text)\n    await asyncio.to_thread(open, 'a.txt')\n";
        let expected: Vec<(usize, Severity)> = (11..=21).map(|line| (line, Severity::Error)).collect();
        assert_eq!(
            findings("services/ops.py", source)
                .iter()
                .map(|finding| (finding.line, finding.severity))
                .collect::<Vec<_>>(),
            expected
        );
    }

    #[test]
    fn asyncio_primitives_and_test_file_io_are_exempt() {
        let source = "import asyncio\nfrom pathlib import Path\nasync def clean() -> None:\n    lock = asyncio.Lock()\n    q = asyncio.Queue()\n    await lock.acquire()\n    await q.get()\n";
        assert!(findings("services/clean.py", source).is_empty());
        let test_io = "from pathlib import Path\nasync def helper(p: Path) -> str:\n    open('a.txt')\n    return p.read_text()\n";
        assert!(findings("tests/test_helper.py", test_io).is_empty());
    }

    #[test]
    fn imported_sync_io_blocks_async_functions() {
        let source = "import fs from 'node:fs';\nimport { readFileSync as read } from 'fs';\nasync function load() {\n  fs.readFileSync('data');\n  read('data');\n  const later = () => fs.readFileSync('data');\n  return later;\n}\nfunction synchronous() { fs.readFileSync('data'); }\nasync function shadowed(fs) { fs.readFileSync('data'); }\n";
        for extension in ["js", "ts", "tsx"] {
            assert_eq!(
                script_findings(extension, source)
                    .iter()
                    .map(|finding| (finding.line, finding.severity))
                    .collect::<Vec<_>>(),
                [(4, Severity::Error), (5, Severity::Error)],
                "{extension}"
            );
        }
    }

    #[test]
    fn async_generator_inside_sync_generator_is_a_boundary() {
        let source = "import fs from 'node:fs';\nexport async function outer() {\n  const syncGen = function* () {\n    yield fs.readFileSync('a.txt', 'utf8');\n  };\n  const asyncGen = async function* () {\n    yield fs.readFileSync('b.txt', 'utf8');\n  };\n  return [syncGen, asyncGen];\n}\n";
        assert_eq!(
            script_findings("ts", source)
                .iter()
                .map(|finding| finding.line)
                .collect::<Vec<_>>(),
            [7]
        );
    }

    #[test]
    fn client_bindings_are_lexical() {
        let source = "import fs from 'node:fs';\nfunction sibling() { const fs = fake; return fs; }\nasync function imported() { fs.readFileSync('data'); }\nasync function destructured(input) { const {fs} = input; fs.readFileSync('data'); }\nasync function renamed({fs: unrelated}) { fs.readFileSync('data'); }\nasync function parameter({other: fs}) { fs.readFileSync('data'); }\nasync function defaults({other: fs = fallback}) { fs.readFileSync('data'); }\nasync function scopes(input) {\n  for (const fs of input) { fs.readFileSync('data'); }\n  try {} catch (fs) { fs.readFileSync('data'); }\n  { const fs = fake; fs.readFileSync('data'); }\n  fs.readFileSync('data');\n}\n";
        for extension in ["js", "ts", "tsx"] {
            assert_eq!(
                script_findings(extension, source)
                    .iter()
                    .map(|finding| finding.line)
                    .collect::<Vec<_>>(),
                [3, 5, 12],
                "{extension}"
            );
        }
    }

    #[test]
    fn async_arrow_methods_and_namespace_imports_are_flagged() {
        let source = "import * as files from 'node:fs';\nimport * as promises from 'node:fs/promises';\nconst load = async () => files.readFileSync('data');\nclass Store {\n  async load() { files.readFileSync('data'); promises.readFile('data'); }\n}\n";
        assert_eq!(
            script_findings("ts", source)
                .iter()
                .map(|finding| (finding.line, finding.severity))
                .collect::<Vec<_>>(),
            [(3, Severity::Error), (5, Severity::Error)]
        );
    }

    #[test]
    fn function_scoped_var_masks_import_but_sibling_var_does_not() {
        let source = "import fs from 'node:fs';\nfunction sibling() { var fs = fake; return fs; }\nasync function load() { fs.readFileSync('data'); }\nasync function local() { if (enabled) { var fs = fake; } fs.readFileSync('data'); }\n";
        assert_eq!(
            script_findings("ts", source)
                .iter()
                .map(|finding| finding.line)
                .collect::<Vec<_>>(),
            [3]
        );
    }

    #[test]
    fn sync_child_process_crypto_and_zlib_are_flagged() {
        let source = "import { execSync, spawnSync } from 'node:child_process';\nimport crypto from 'node:crypto';\nimport zlib from 'zlib';\nasync function handler() {\n  execSync('ls');\n  spawnSync('ls');\n  crypto.pbkdf2Sync('p', 's', 100, 32, 'sha256');\n  crypto.scryptSync('p', 's', 32);\n  zlib.gzipSync('hello');\n  zlib.gunzipSync(buf);\n  zlib.deflateSync('hello');\n  zlib.inflateSync(buf);\n}\nfunction syncHelper() {\n  execSync('ls');\n  zlib.gzipSync('hello');\n}\n";
        let expected: Vec<(usize, Severity)> = (5..=12).map(|line| (line, Severity::Error)).collect();
        assert_eq!(
            script_findings("ts", source)
                .iter()
                .map(|finding| (finding.line, finding.severity))
                .collect::<Vec<_>>(),
            expected
        );
    }
}
