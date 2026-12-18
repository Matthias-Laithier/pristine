use super::file_facts::{Facts, upsert_min};
use crate::checks::boundaries::execution_b::rust_safety::is_in_rust_test_scope;
use crate::files::path_roles::is_test_path;
use crate::imports::paths::split;
use crate::imports::rust_imports::is_rust_test_support;
use crate::syntax::{ParsedFile, line_of};
use tree_sitter::Node;

const RUST_HINTS: &[&str] = &[
    "reqwest::Client",
    "ClientBuilder",
    "PgPoolOptions",
    "MySqlPoolOptions",
    "SqlitePoolOptions",
    "PgPool::connect",
    "SqlitePool::connect",
    "redis::Client",
    "Runtime::new",
    "Builder::new_multi_thread",
];
const RUST_CONSTRUCTORS: &[(&str, &str)] = &[
    ("reqwest::Client::new", "reqwest::Client"),
    ("reqwest::Client::builder", "reqwest::Client"),
    ("reqwest::ClientBuilder::new", "reqwest::Client"),
    ("PgPoolOptions::new", "sqlx::PgPool"),
    ("MySqlPoolOptions::new", "sqlx::MySqlPool"),
    ("SqlitePoolOptions::new", "sqlx::SqlitePool"),
    ("PgPool::connect", "sqlx::PgPool"),
    ("SqlitePool::connect", "sqlx::SqlitePool"),
    ("redis::Client::open", "redis::Client"),
    ("tokio::runtime::Runtime::new", "tokio::runtime::Runtime"),
    ("Builder::new_multi_thread", "tokio::runtime::Runtime"),
];
const EXEMPT_DIRECTORIES: &[&str] = &["benches", "examples", "test_helpers"];
const EXEMPT_FILES: &[&str] = &["testutil.rs", "test_util.rs", "test_utils.rs", "testing.rs"];

fn is_cargo_support_path(path: &str) -> bool {
    let (directory, name) = split(path);
    EXEMPT_FILES.contains(&name) || directory.split('/').any(|part| EXEMPT_DIRECTORIES.contains(&part))
}

pub fn is_rust_eligible(path: &str) -> bool {
    path.ends_with(".rs") && !is_test_path(path) && !is_rust_test_support(path) && !is_cargo_support_path(path)
}

fn is_tests_module(parsed: &ParsedFile, item: Node<'_>) -> bool {
    if item.kind() != "mod_item" {
        return false;
    }
    item.child_by_field_name("name")
        .is_some_and(|name| parsed.node_text(name) == "tests")
}

fn in_tests_module(parsed: &ParsedFile, node: Node<'_>) -> bool {
    let mut current = Some(node);
    while let Some(item) = current {
        if is_tests_module(parsed, item) {
            return true;
        }
        current = item.parent();
    }
    false
}

fn in_test_scope(parsed: &ParsedFile, node: Node<'_>) -> bool {
    is_in_rust_test_scope(parsed, node) || in_tests_module(parsed, node)
}

fn path_matches(callee: &str, pattern: &str) -> bool {
    callee == pattern
        || callee
            .strip_suffix(pattern)
            .is_some_and(|prefix| prefix.ends_with("::"))
}

fn call_fact(parsed: &ParsedFile, call: Node<'_>) -> Option<(String, usize)> {
    let callee = parsed.callee_of(call);
    let (_, key) = RUST_CONSTRUCTORS
        .iter()
        .find(|(pattern, _)| path_matches(callee.as_ref(), pattern))?;
    Some(((*key).to_string(), line_of(call)))
}

pub fn may_contain_rust_singleton(text: &str) -> bool {
    RUST_HINTS.iter().any(|hint| text.contains(hint))
}

pub fn extract_rust_singletons(parsed: &ParsedFile) -> Facts {
    if parsed.is_test || !may_contain_rust_singleton(&parsed.text) {
        return Vec::new();
    }
    parsed
        .nodes_of(&["call_expression"])
        .into_iter()
        .filter(|call| !in_test_scope(parsed, *call))
        .filter_map(|call| call_fact(parsed, call))
        .fold(Vec::new(), |mut facts, (key, line)| {
            upsert_min(&mut facts, key, line);
            facts
        })
}
