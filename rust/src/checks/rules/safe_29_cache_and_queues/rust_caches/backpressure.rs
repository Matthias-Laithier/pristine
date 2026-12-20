use tree_sitter::Node;

use crate::checks::boundaries::backend::common::ParsedFile;
use crate::checks::boundaries::backend::rust_support::{
    RustBindings, call_arguments, callee, compact, first_argument, function_node, is_usize_max, method,
};

const CHANNEL_PATHS: &[&str] = &[
    "tokio::sync::mpsc::unbounded_channel",
    "mpsc::unbounded_channel",
    "crossbeam::channel::unbounded",
    "crossbeam_channel::unbounded",
    "flume::unbounded",
    "futures::channel::mpsc::unbounded",
    "futures_channel::mpsc::unbounded",
    "async_channel::unbounded",
    "kanal::unbounded",
    "kanal::unbounded_async",
    "loole::unbounded",
    "smol::channel::unbounded",
    "async_std::channel::unbounded",
];
const BOUNDED_CHANNEL_PATHS: &[&str] = &[
    "tokio::sync::mpsc::channel",
    "tokio::sync::broadcast::channel",
    "futures::channel::mpsc::channel",
    "futures_channel::mpsc::channel",
    "crossbeam::channel::bounded",
    "crossbeam_channel::bounded",
    "flume::bounded",
    "async_channel::bounded",
    "kanal::bounded",
    "kanal::bounded_async",
    "loole::bounded",
    "smol::channel::bounded",
    "async_std::channel::bounded",
];
const UNBOUNDED_CACHE_PATHS: &[&str] = &[
    "cached::UnboundCache::new",
    "lru::LruCache::unbounded",
    "lru::LruCache::unbounded_with_hasher",
];
const MOKA_BUILDERS: &[&str] = &[
    "moka::future::Cache::builder",
    "moka::sync::Cache::builder",
    "moka::future::CacheBuilder::default",
    "moka::sync::CacheBuilder::default",
    "mini_moka::sync::Cache::builder",
    "mini_moka::unsync::Cache::builder",
];
const MOKA_BOUNDS: &[&str] = &["max_capacity", "time_to_live", "time_to_idle", "expire_after"];
const CHANNEL_MESSAGE: &str = "unbounded channel without backpressure; use a bounded channel with an explicit capacity";
const UNBOUNDED_CACHE_MESSAGE: &str =
    "unbounded cache without capacity or TTL bound; set max_capacity, time_to_live, or time_to_idle";
const STREAM_BUFFER_MESSAGE: &str =
    "unbounded stream buffering with usize::MAX disables backpressure; pass an explicit concurrency limit";
const BODY_LIMIT_MESSAGE: &str = "unbounded HTTP body buffering disables size limits; pass an explicit byte limit";

pub(super) struct BackpressureContext {
    pub(super) has_body_limit_layer: bool,
    pub(super) has_unbounded: bool,
    pub(super) has_usize_max: bool,
    pub(super) has_unbound_cache: bool,
    pub(super) has_moka: bool,
    pub(super) has_default_body_limit: bool,
    pub(super) has_redis: bool,
}

impl BackpressureContext {
    pub(super) fn has_call_targets(&self) -> bool {
        self.has_unbounded
            || self.has_usize_max
            || self.has_unbound_cache
            || self.has_moka
            || self.has_default_body_limit
            || self.has_redis
    }
}

pub(super) fn backpressure_message(
    parsed: &ParsedFile,
    call: Node<'_>,
    raw: &str,
    bindings: &RustBindings,
    context: &BackpressureContext,
) -> Option<&'static str> {
    if is_unbounded_channel(parsed, call, raw, bindings, context) {
        return Some(CHANNEL_MESSAGE);
    }
    if is_unbounded_cache(parsed, call, raw, bindings, context) {
        return Some(UNBOUNDED_CACHE_MESSAGE);
    }
    if context.has_usize_max && is_unbounded_stream_buffer(parsed, call, bindings) {
        return Some(STREAM_BUFFER_MESSAGE);
    }
    if is_unbounded_body_buffer(parsed, call, raw, bindings, context) {
        return Some(BODY_LIMIT_MESSAGE);
    }
    None
}

fn is_unbounded_channel(
    parsed: &ParsedFile,
    call: Node<'_>,
    raw: &str,
    bindings: &RustBindings,
    context: &BackpressureContext,
) -> bool {
    if context.has_unbounded && bindings.matches_any(raw, CHANNEL_PATHS) {
        return true;
    }
    context.has_usize_max
        && bindings.matches_any(raw, BOUNDED_CHANNEL_PATHS)
        && first_argument(call).is_some_and(|arg| is_usize_max(parsed, arg))
}

fn is_unbounded_cache(
    parsed: &ParsedFile,
    call: Node<'_>,
    raw: &str,
    bindings: &RustBindings,
    context: &BackpressureContext,
) -> bool {
    let direct =
        (context.has_unbounded || context.has_unbound_cache) && bindings.matches_any(raw, UNBOUNDED_CACHE_PATHS);
    direct || (context.has_moka && is_unbounded_moka_builder(parsed, call, bindings))
}

fn is_unbounded_moka_builder(parsed: &ParsedFile, call: Node<'_>, bindings: &RustBindings) -> bool {
    if !matches!(method(parsed, call).as_deref(), Some("build" | "build_with_hasher")) {
        return false;
    }
    let Some((root, bounded)) = moka_builder_root(parsed, call) else {
        return false;
    };
    bindings.matches_any(&root, MOKA_BUILDERS) && !bounded
}

fn moka_builder_root(parsed: &ParsedFile, mut current: Node<'_>) -> Option<(String, bool)> {
    let mut bounded = false;
    loop {
        let function = function_node(current)?;
        if function.kind() != "field_expression" {
            return Some((callee(parsed, current), bounded));
        }
        let name = compact(parsed, function.child_by_field_name("field"));
        bounded |= MOKA_BOUNDS.contains(&name.as_str());
        let receiver = function.child_by_field_name("value")?;
        if receiver.kind() != "call_expression" {
            return None;
        }
        current = receiver;
    }
}

fn is_unbounded_stream_buffer(parsed: &ParsedFile, call: Node<'_>, bindings: &RustBindings) -> bool {
    bindings.has_root(&["futures", "futures_util", "tokio_stream"])
        && matches!(method(parsed, call).as_deref(), Some("buffered" | "buffer_unordered"))
        && first_argument(call).is_some_and(|arg| is_usize_max(parsed, arg))
}

fn is_unbounded_body_buffer(
    parsed: &ParsedFile,
    call: Node<'_>,
    raw: &str,
    bindings: &RustBindings,
    context: &BackpressureContext,
) -> bool {
    if context.has_usize_max && bindings.matches_any(raw, &["axum::body::to_bytes"]) {
        return call_arguments(call)
            .get(1)
            .is_some_and(|arg| is_usize_max(parsed, *arg));
    }
    context.has_default_body_limit
        && !context.has_body_limit_layer
        && bindings.matches_any(raw, &["axum::extract::DefaultBodyLimit::disable"])
}
