mod collections;
mod limiters;
mod python;
mod rust;
mod rust_collections;
mod scripts;
mod work;

#[cfg(test)]
mod rust_tests;
#[cfg(test)]
mod tests;

use std::sync::LazyLock;

use aho_corasick::AhoCorasick;
use regex::Regex;
use rustc_hash::FxHashSet;
use tree_sitter::Node;

use crate::checks::boundaries::execution_a::{common, rust_paths};
use crate::checks::definitions::{CheckLanguages, FileCheck, FileVisitor, FindingScope, NodeVisitor, VisitorFileCheck};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::Finding;
use crate::syntax::{Language, ParsedFile, named_children};

const CHECK_ID: &str = "SAFE-8";
const FIX: &str =
    "run it through an asyncio.Semaphore or a bounded pool, or iterate a collection with a named fixed bound";
const PYTHON_REQUIRED_TEXT: &[&str] = &["gather", "TaskGroup", "create_task_group"];
const SCRIPT_REQUIRED_TEXT: &[&str] = &["Promise", "all", "map", "async", "await"];
const RUST_PRIMARY_TEXT: &[&str] = &["join_all", "tokio", "JoinSet"];
const RUST_KINDS: &[&str] = &["call_expression"];
const SCRIPT_KINDS: &[&str] = &["call_expression"];
const PYTHON_KINDS: &[&str] = &["call", "with_item"];
const RUST_BOUNDS: &[&str] = &[
    "Semaphore",
    "acquire_owned",
    "acquire",
    "buffer_unordered",
    "buffered",
    "chunks",
    "LIMIT",
    "MAX_CONCUR",
];
const RUST_DYNAMIC_MARKERS: &[&str] = &[
    "vec!",
    ".iter",
    ".into_iter",
    ".map",
    ".filter",
    ".flat_map",
    ".collect",
    ".clone",
    ".to_vec",
    ".values",
    ".keys",
    ".next",
    ".pop",
    ".is_empty",
    ".len",
    "::iter",
    "::stream",
];
const LOOP_CLAUSE_KINDS: &[&str] = &["for_statement", "for_in_clause"];
const TIMEOUT_ARGUMENTS: &[&str] = &[
    "timeout",
    "deadline",
    "connect_timeout",
    "read_timeout",
    "write_timeout",
    "pool_timeout",
];
const SIZE_CALLS: &[&str] = &["min", "max"];
const TRANSPARENT_WRAPPERS: &[&str] = &["enumerate", "sorted", "reversed", "list", "tuple", "set"];
const MAPPING_VIEWS: &[&str] = &["items", "keys", "values"];
const LIMITER_FACTORIES: &[&str] = &[
    "asyncio.Semaphore",
    "asyncio.BoundedSemaphore",
    "asyncio.Queue",
    "anyio.Semaphore",
    "anyio.CapacityLimiter",
];
const ACQUIRING_METHODS: &[&str] = &["acquire", "get"];
const TASK_WRAPPERS: &[&str] = &["asyncio.create_task", "asyncio.ensure_future"];
const SPAWN_METHODS: &[&str] = &["create_task", "start_soon"];
const SIZE_KEYS: &[&str] = &["limit", "size", "pageSize", "take", "maxResults", "count"];
const WORKFLOW_PREFIXES: &[&str] = &["@temporalio/", "@mistralai/workflows/"];
const PROMISE_ALL: &str = "Promise.all";
const SCRIPT_FIX: &str = "use a bounded concurrency limiter";
static DURABLE_WORKFLOW_PACKAGE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"\A(temporalio|mistralai\.workflows)(\.|$)").ok());
static RUST_FAN_OUT_PREFILTER: LazyLock<Option<AhoCorasick>> =
    LazyLock::new(|| AhoCorasick::new(RUST_PRIMARY_TEXT).ok());

pub const CHECK: VisitorFileCheck = VisitorFileCheck {
    check: FileCheck {
        check_id: CHECK_ID,
        anchor: FindingScope::Line,
        title: "Unbounded Concurrent Fan-Out",
        summary: concat!(
            "Python asyncio.gather over a spread comprehension or map, and TaskGroup spawns in a loop, that start work ",
            "per item of an awaited load, where neither the fanned coroutine nor the loop body holds an asyncio or anyio ",
            "semaphore or limiter with async with. A load is the awaited result of an imported function or of a method on ",
            "another object than the method's own receiver, or a collection derived from one, and every assignment of the ",
            "iterated name must be a load. Parameters, functions and methods of the same file, fields and items of a loaded ",
            "record, slices, literals, loads that pass a size, tests, and durable workflow modules are exempt. JS/TS ",
            "Promise.all(items.map(async ...)) over a variable assigned only awaited imported loads, with awaited callback ",
            "work. Parameters, local loads, sized loads, tests and durable workflows are exempt. Callbacks using an imported ",
            "p-limit factory's limiter are exempt. Rust join_all/try_join_all over dynamic collections and tokio::spawn or ",
            "JoinSet spawns in loops without a concurrency bound are reported; small fixed literals, rayon, tests and bounded ",
            "work are exempt."
        ),
        languages: CheckLanguages::All,
        run: check_unbounded_fan_out,
    },
    visitor: NodeVisitor::Stateful {
        kinds: visitor_kinds,
        start: start_visitor,
    },
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::production(
    "src/fanout.rs",
    "async fn fan_out(urls: Vec<String>) {\n    let futures = urls.into_iter().map(fetch);\n    let _ = futures::future::join_all(futures).await;\n}\n",
));

pub struct PyCtx<'a> {
    pub parsed: &'a ParsedFile,
    pub bindings: common::Bindings,
    pub imported: FxHashSet<String>,
}

pub struct Limiters {
    named: FxHashSet<(usize, String)>,
    attributes: FxHashSet<String>,
    bindings: common::Bindings,
}

fn durable_workflow(module: &str) -> bool {
    DURABLE_WORKFLOW_PACKAGE
        .as_ref()
        .is_some_and(|pattern| pattern.is_match(module))
}

pub fn loop_clauses(loop_node: Node<'_>) -> Vec<Node<'_>> {
    match loop_node.kind() {
        "for_statement" => vec![loop_node],
        _ => named_children(loop_node),
    }
    .into_iter()
    .filter(|clause| LOOP_CLAUSE_KINDS.contains(&clause.kind()))
    .collect()
}

fn visitor_kinds(language: Language) -> &'static [&'static str] {
    match language {
        Language::Rust => RUST_KINDS,
        Language::Python => PYTHON_KINDS,
        lang if lang.is_script() => SCRIPT_KINDS,
        _ => &[],
    }
}

fn may_fan_out(parsed: &ParsedFile) -> bool {
    if parsed.is_test || (parsed.language == Language::Rust && rust_paths::is_cargo_support(parsed)) {
        return false;
    }
    match parsed.language {
        Language::Python => PYTHON_REQUIRED_TEXT.iter().any(|token| parsed.text.contains(token)),
        language if language.is_script() => SCRIPT_REQUIRED_TEXT.iter().all(|token| parsed.text.contains(token)),
        Language::Rust => {
            RUST_FAN_OUT_PREFILTER
                .as_ref()
                .is_some_and(|ac| ac.is_match(parsed.bytes()))
                && (parsed.text.contains("join_all") || parsed.text.contains("spawn"))
        }
        _ => false,
    }
}

fn start_visitor<'a>(parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    if !may_fan_out(parsed) {
        return None;
    }
    match parsed.language {
        Language::Rust => rust::start_rust(),
        Language::Python => python::start_python(parsed),
        lang if lang.is_script() => scripts::start_script(parsed),
        _ => None,
    }
}

pub fn check_unbounded_fan_out(parsed: &ParsedFile) -> Vec<Finding> {
    CHECK.visitor.run(parsed)
}
