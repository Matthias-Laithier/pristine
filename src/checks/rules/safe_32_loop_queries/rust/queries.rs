use std::sync::LazyLock;

use aho_corasick::AhoCorasick;
use rustc_hash::FxHashSet;
use tree_sitter::Node;

use super::diesel::is_diesel_query;
use super::redis::{collect_redis_pipelines, is_redis_query};
use super::sqlx_queries::sqlx_query_path;
use crate::checks::boundaries::backend::common::ParsedFile;
use crate::checks::boundaries::backend::rust_support::{
    RustBindings, RustScopes, call_arguments, callee, function_node, method,
};

static CRATE_PREFILTER_AC: LazyLock<Option<AhoCorasick>> =
    LazyLock::new(|| AhoCorasick::new(["sqlx", "diesel", "rusqlite", "tokio_postgres", "redis", "reqwest"]).ok());
const DB_ROOTS: &[&str] = &["sqlx", "diesel", "diesel_async", "rusqlite", "tokio_postgres"];
const DB_METHODS: &[&str] = &[
    "fetch_one",
    "fetch_all",
    "fetch_optional",
    "execute",
    "query_one",
    "query_opt",
    "query_row",
];
const REQWEST_HTTP_IMPORTS: &[&str] = &[
    "reqwest",
    "reqwest::blocking",
    "reqwest::Client",
    "reqwest::blocking::Client",
    "reqwest::RequestBuilder",
    "reqwest::blocking::RequestBuilder",
    "reqwest::get",
];
const HTTP_BUILDER_HINTS: &[&str] = &[
    ".get(",
    ".post(",
    ".put(",
    ".patch(",
    ".delete(",
    ".head(",
    ".request(",
    ".header(",
    ".headers(",
    ".json(",
    ".form(",
    ".body(",
    ".query(",
    ".bearer_auth(",
    ".basic_auth(",
    ".timeout(",
    "reqwest::",
];

pub(super) struct QueryContext<'a> {
    pub(super) scopes: RustScopes,
    redis_pipelines: FxHashSet<&'a str>,
}

impl<'a> QueryContext<'a> {
    pub(super) fn from(parsed: &'a ParsedFile) -> Self {
        let scopes = RustScopes::from(parsed);
        let redis_pipelines = if scopes.any_has_root(&["redis"]) {
            collect_redis_pipelines(parsed)
        } else {
            FxHashSet::default()
        };
        Self {
            scopes,
            redis_pipelines,
        }
    }

    pub(super) fn has_any(&self) -> bool {
        self.scopes.any_has_root(DB_ROOTS)
            || self.scopes.any_has_root(&["redis"])
            || self.scopes.any_imports(REQWEST_HTTP_IMPORTS)
    }

    pub(super) fn any_sqlx(&self) -> bool {
        self.scopes.any_has_root(&["sqlx"])
    }

    pub(super) fn any_diesel(&self) -> bool {
        self.scopes.any_has_root(&["diesel", "diesel_async"])
    }
}

pub(super) fn prefilter_matches(parsed: &ParsedFile) -> bool {
    CRATE_PREFILTER_AC.as_ref().is_none_or(|ac| ac.is_match(parsed.bytes()))
}

pub(super) fn query_kind(
    parsed: &ParsedFile,
    call: Node<'_>,
    context: &QueryContext<'_>,
    loop_kind: &str,
) -> Option<&'static str> {
    let bindings = context.scopes.for_node(call);
    let raw = callee(parsed, call);
    let method = method(parsed, call);
    let method_name = method.as_deref();
    if is_db_query(parsed, call, &raw, method_name, bindings) {
        return Some("database query");
    }
    if bindings.has_root(&["redis"])
        && is_redis_query(parsed, call, &raw, method_name, bindings, &context.redis_pipelines)
    {
        return Some("Redis query");
    }
    if bindings.imports_any(REQWEST_HTTP_IMPORTS)
        && loop_kind == "for_expression"
        && is_http_send(parsed, call, method_name)
    {
        return Some("HTTP request");
    }
    None
}

fn is_db_query(
    parsed: &ParsedFile,
    call: Node<'_>,
    raw: &str,
    method_name: Option<&str>,
    bindings: &RustBindings,
) -> bool {
    let sql_or_method = bindings.has_root(DB_ROOTS)
        && (sqlx_query_path(raw, bindings) || method_name.is_some_and(|name| DB_METHODS.contains(&name)));
    sql_or_method
        || (bindings.has_root(&["diesel", "diesel_async"]) && is_diesel_query(parsed, call, raw, method_name, bindings))
}

fn is_http_send(parsed: &ParsedFile, call: Node<'_>, method_name: Option<&str>) -> bool {
    if method_name != Some("send") || !call_arguments(call).is_empty() {
        return false;
    }
    let Some(receiver) = function_node(call).and_then(|function| function.child_by_field_name("value")) else {
        return false;
    };
    let text = parsed.node_text(receiver);
    HTTP_BUILDER_HINTS.iter().any(|hint| text.contains(hint))
        || matches!(text, "req" | "request" | "http_req" | "http_request")
}
