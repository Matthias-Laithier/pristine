use tree_sitter::Node;

use super::super::common::{CACHES_CHECK_ID, Finding, Language, ParsedFile, error, line_of, sorted};
use super::super::rust_support::{callee, compact, in_test_scope, path_matches};
use crate::imports::rust_imports::{RustImport, extract_rust_imports};
use crate::syntax::named_children;

const CHANNEL_PATHS: &[&str] = &[
    "tokio::sync::mpsc::unbounded_channel",
    "mpsc::unbounded_channel",
    "crossbeam::channel::unbounded",
    "crossbeam_channel::unbounded",
    "flume::unbounded",
    "futures::channel::mpsc::unbounded",
    "futures_channel::mpsc::unbounded",
    "async_channel::unbounded",
];
const NON_PRODUCTION_DIRS: &[&str] = &["benches", "examples", "test_helpers"];
const NON_PRODUCTION_FILES: &[&str] = &["build.rs", "testutil.rs", "test_util.rs", "test_utils.rs", "testing.rs"];
const PREFILTER: &[&str] = &["unbounded", "#[cached", "redis", ".keys("];
const CHANNEL_MESSAGE: &str = "unbounded channel without backpressure; use a bounded channel with an explicit capacity";
const CACHE_MESSAGE: &str = "unbounded #[cached] attribute without size or time; pass size = ... or time = ...";
const REDIS_MESSAGE: &str = "Redis KEYS scan blocks the single-threaded server in production; use SCAN instead";

pub fn check_rust_caches(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.language != Language::Rust || exempt_path(parsed) || !mentioned(parsed) {
        return Vec::new();
    }
    let imports = extract_rust_imports(&parsed.text, &parsed.tree);
    let mut findings = call_findings(parsed, &imports);
    findings.extend(cached_findings(parsed));
    sorted(findings)
}

fn mentioned(parsed: &ParsedFile) -> bool {
    PREFILTER.iter().any(|token| parsed.text.contains(token))
}

fn exempt_path(parsed: &ParsedFile) -> bool {
    if parsed.is_test {
        return true;
    }
    let path = parsed.pure_path();
    let file = path.file_name().and_then(|name| name.to_str());
    file.is_some_and(|name| NON_PRODUCTION_FILES.contains(&name))
        || path
            .components()
            .filter_map(|component| component.as_os_str().to_str())
            .any(|name| NON_PRODUCTION_DIRS.contains(&name))
}

fn call_findings(parsed: &ParsedFile, imports: &[RustImport]) -> Vec<Finding> {
    parsed
        .nodes_of(&["call_expression"])
        .into_iter()
        .filter(|call| !in_test_scope(parsed, *call))
        .filter_map(|call| call_message(parsed, call, imports))
        .map(|(call, message)| error(parsed, line_of(call), CACHES_CHECK_ID, message))
        .collect()
}

fn call_message<'tree>(
    parsed: &ParsedFile,
    call: Node<'tree>,
    imports: &[RustImport],
) -> Option<(Node<'tree>, &'static str)> {
    let raw = callee(parsed, call);
    if is_unbounded_channel(&raw, imports) {
        return Some((call, CHANNEL_MESSAGE));
    }
    if redis_command(parsed, call, &raw, imports) || redis_keys(parsed, call, &raw) {
        return Some((call, REDIS_MESSAGE));
    }
    None
}

fn is_unbounded_channel(raw: &str, imports: &[RustImport]) -> bool {
    CHANNEL_PATHS.iter().any(|target| path_matches(raw, target)) || imported_factory(imports, raw)
}

fn imported_factory(imports: &[RustImport], raw: &str) -> bool {
    if raw.contains("::") {
        return false;
    }
    imports.iter().any(|import| import_matches(import, raw))
}

fn import_matches(import: &RustImport, raw: &str) -> bool {
    if import.is_mod_decl || import.in_test {
        return false;
    }
    CHANNEL_PATHS
        .iter()
        .any(|target| import.path.as_str() == *target && raw == target.rsplit("::").next().unwrap_or(*target))
}

fn redis_command(parsed: &ParsedFile, call: Node<'_>, raw: &str, imports: &[RustImport]) -> bool {
    let imported = raw == "cmd"
        && imports
            .iter()
            .any(|import| !import.is_mod_decl && !import.in_test && import.path.as_str() == "redis::cmd");
    if !path_matches(raw, "redis::cmd") && !imported {
        return false;
    }
    first_string(parsed, call).is_some_and(|value| value.eq_ignore_ascii_case("KEYS"))
}

fn redis_keys(parsed: &ParsedFile, call: Node<'_>, raw: &str) -> bool {
    if !parsed.text.contains("redis") || !raw.ends_with(".keys") {
        return false;
    }
    first_string(parsed, call).is_some_and(|value| value == "*")
}

fn first_string<'a>(parsed: &'a ParsedFile, call: Node<'_>) -> Option<&'a str> {
    string_value(parsed, first_argument(call)?)
}

fn first_argument<'tree>(call: Node<'tree>) -> Option<Node<'tree>> {
    let arguments = call.child_by_field_name("arguments")?;
    named_children(arguments)
        .into_iter()
        .find(|node| !matches!(node.kind(), "line_comment" | "block_comment"))
}

fn string_value<'a>(parsed: &'a ParsedFile, node: Node<'_>) -> Option<&'a str> {
    if !matches!(node.kind(), "string_literal" | "raw_string_literal") {
        return None;
    }
    let raw = parsed.node_text(node);
    let quote = raw.find('"')?;
    let hashes = raw.as_bytes()[..quote].iter().filter(|byte| **byte == b'#').count();
    raw.get(quote + 1..raw.len().checked_sub(1 + hashes)?)
}

fn cached_findings(parsed: &ParsedFile) -> Vec<Finding> {
    parsed
        .nodes_of(&["attribute_item"])
        .into_iter()
        .filter(|attribute| !in_test_scope(parsed, *attribute))
        .filter_map(|attribute| cached_message(parsed, attribute))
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
    (!bounded).then_some((item, CACHE_MESSAGE))
}

fn has_cache_bound(parsed: &ParsedFile, arguments: Node<'_>) -> bool {
    named_children(arguments).into_iter().any(|node| {
        node.kind() == "identifier"
            && matches!(parsed.node_text(node), "size" | "time")
            && node.next_sibling().is_some_and(|sibling| sibling.kind() == "=")
    })
}
