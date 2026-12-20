mod backpressure;

use std::sync::LazyLock;

use aho_corasick::AhoCorasick;
use tree_sitter::Node;

use crate::checks::boundaries::backend::common::{
    CACHES_CHECK_ID, Finding, Language, ParsedFile, error, line_of, sorted,
};
use crate::checks::boundaries::backend::rust_support::{
    RustBindings, RustScopes, callee, compact, first_string, in_test_scope,
};
use crate::files::is_non_production_rust_target;
use crate::syntax::named_children;
use crate::syntax::parsing::typed_subtree_nodes;
use backpressure::{BackpressureContext, backpressure_message};

const BOUNDED_CACHED_TYPES: &[&str] = &["SizedCache", "TimedCache", "TimedSizedCache"];
const PREFILTER: &[&str] = &[
    "unbounded",
    "UnboundCache",
    "cached",
    "redis",
    "moka",
    "usize::MAX",
    "DefaultBodyLimit",
];
const UNBOUNDED_CRATES: &[&str] = &[
    "tokio",
    "mpsc",
    "crossbeam",
    "flume",
    "futures",
    "async_channel",
    "kanal",
    "loole",
    "smol",
    "async_std",
    "lru",
];
const USIZE_MAX_CRATES: &[&str] = &[
    "tokio",
    "futures",
    "crossbeam",
    "flume",
    "async_channel",
    "kanal",
    "loole",
    "smol",
    "async_std",
    "axum",
];
static PREFILTER_AC: LazyLock<Option<AhoCorasick>> = LazyLock::new(|| AhoCorasick::new(PREFILTER).ok());
static UNBOUNDED_CRATES_AC: LazyLock<Option<AhoCorasick>> = LazyLock::new(|| AhoCorasick::new(UNBOUNDED_CRATES).ok());
static USIZE_MAX_CRATES_AC: LazyLock<Option<AhoCorasick>> = LazyLock::new(|| AhoCorasick::new(USIZE_MAX_CRATES).ok());
const CACHE_ATTR_MESSAGE: &str = "unbounded #[cached] attribute without size or time; pass size = ... or time = ...";
const REDIS_MESSAGE: &str = "Redis KEYS scan blocks the single-threaded server in production; use SCAN instead";

pub fn check_rust_caches(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.language != Language::Rust
        || parsed.is_test
        || !mentioned(parsed)
        || is_non_production_rust_target(parsed.pure_path())
    {
        return Vec::new();
    }
    let context = build_context(parsed);
    let has_cached = parsed.text.contains('#') && parsed.text.contains("cached");
    if !context.has_call_targets() && !has_cached {
        return Vec::new();
    }
    let mut findings = if context.has_call_targets() {
        let scopes = RustScopes::from(parsed);
        call_findings(parsed, &scopes, &context)
    } else {
        Vec::new()
    };
    if has_cached {
        findings.extend(cached_findings(parsed));
    }
    sorted(findings)
}

fn build_context(parsed: &ParsedFile) -> BackpressureContext {
    let bytes = parsed.bytes();
    let has_default_body_limit = parsed.text.contains("DefaultBodyLimit");
    BackpressureContext {
        has_body_limit_layer: has_default_body_limit && parsed.text.contains("RequestBodyLimitLayer"),
        has_unbounded: parsed.text.contains("unbounded")
            && UNBOUNDED_CRATES_AC.as_ref().is_some_and(|ac| ac.is_match(bytes)),
        has_usize_max: parsed.text.contains("usize::MAX")
            && USIZE_MAX_CRATES_AC.as_ref().is_some_and(|ac| ac.is_match(bytes)),
        has_unbound_cache: parsed.text.contains("UnboundCache"),
        has_moka: parsed.text.contains("moka"),
        has_default_body_limit,
        has_redis: parsed.text.contains("redis"),
    }
}

fn mentioned(parsed: &ParsedFile) -> bool {
    PREFILTER_AC.as_ref().is_some_and(|ac| ac.is_match(parsed.bytes()))
}

fn call_findings(parsed: &ParsedFile, scopes: &RustScopes, context: &BackpressureContext) -> Vec<Finding> {
    typed_subtree_nodes(parsed.root(), &["call_expression"])
        .into_iter()
        .filter_map(|call| {
            let (call, message) = call_message(parsed, call, scopes.for_node(call), context)?;
            (!in_test_scope(parsed, call)).then_some((call, message))
        })
        .map(|(call, message)| error(parsed, line_of(call), CACHES_CHECK_ID, message))
        .collect()
}

fn call_message<'tree>(
    parsed: &ParsedFile,
    call: Node<'tree>,
    bindings: &RustBindings,
    context: &BackpressureContext,
) -> Option<(Node<'tree>, &'static str)> {
    let raw = callee(parsed, call);
    if let Some(message) = backpressure_message(parsed, call, &raw, bindings, context) {
        return Some((call, message));
    }
    if context.has_redis && (redis_command(parsed, call, &raw, bindings) || redis_keys(parsed, call, &raw)) {
        return Some((call, REDIS_MESSAGE));
    }
    None
}

fn redis_command(parsed: &ParsedFile, call: Node<'_>, raw: &str, bindings: &RustBindings) -> bool {
    bindings.matches_any(raw, &["redis::cmd"])
        && first_string(parsed, call).is_some_and(|value| value.eq_ignore_ascii_case("KEYS"))
}

fn redis_keys(parsed: &ParsedFile, call: Node<'_>, raw: &str) -> bool {
    if !raw.ends_with(".keys") {
        return false;
    }
    first_string(parsed, call).is_some_and(|value| value.contains('*') || value.contains('?'))
}

fn cached_findings(parsed: &ParsedFile) -> Vec<Finding> {
    typed_subtree_nodes(parsed.root(), &["attribute_item"])
        .into_iter()
        .filter_map(|attribute| {
            let (attribute, message) = cached_message(parsed, attribute)?;
            (!in_test_scope(parsed, attribute)).then_some((attribute, message))
        })
        .map(|(attribute, message)| error(parsed, line_of(attribute), CACHES_CHECK_ID, message))
        .collect()
}

fn cached_message<'tree>(parsed: &ParsedFile, item: Node<'tree>) -> Option<(Node<'tree>, &'static str)> {
    let attribute = named_children(item)
        .into_iter()
        .find(|node| node.kind() == "attribute")?;
    let name = named_children(attribute)
        .into_iter()
        .next()
        .map(|node| compact(parsed, Some(node)))?;
    if !matches!(name.trim_start_matches("::"), "cached" | "cached::proc_macro::cached") {
        return None;
    }
    let bounded = attribute
        .child_by_field_name("arguments")
        .is_some_and(|arguments| has_cache_bound(parsed, arguments));
    (!bounded).then_some((item, CACHE_ATTR_MESSAGE))
}

fn has_cache_bound(parsed: &ParsedFile, arguments: Node<'_>) -> bool {
    let text = parsed.node_text(arguments);
    if BOUNDED_CACHED_TYPES.iter().any(|ty| text.contains(ty)) {
        return true;
    }
    named_children(arguments).into_iter().any(|node| {
        node.kind() == "identifier"
            && matches!(parsed.node_text(node), "size" | "time")
            && node.next_sibling().is_some_and(|sibling| sibling.kind() == "=")
    })
}
