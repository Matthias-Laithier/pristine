use std::sync::LazyLock;

use aho_corasick::AhoCorasick;
use tree_sitter::Node;

use crate::checks::boundaries::backend::common::ParsedFile;
use crate::checks::boundaries::backend::rust_support::{RustScopes, callee, function_node};

const PREFILTER: &[&str] = &[
    "reqwest",
    "ClientBuilder",
    "PgPoolOptions",
    "MySqlPoolOptions",
    "SqlitePoolOptions",
    "AnyPoolOptions",
    "PoolOptions",
    "PgPool",
    "MySqlPool",
    "SqlitePool",
    "AnyPool",
    "PgConnection",
    "MySqlConnection",
    "MysqlConnection",
    "SqliteConnection",
    "AsyncPgConnection",
    "AsyncMysqlConnection",
    "redis",
    "ClusterClient",
    "tokio_postgres",
    "mongodb",
    "r2d2",
    "bb8",
    "deadpool",
];
const HEAVYWEIGHT: &[&str] = &[
    "reqwest::Client::new",
    "reqwest::Client::builder",
    "reqwest::ClientBuilder::new",
    "reqwest::blocking::Client::new",
    "reqwest::blocking::Client::builder",
    "reqwest::blocking::ClientBuilder::new",
    "ClientBuilder::new",
    "sqlx::postgres::PgPoolOptions::new",
    "sqlx::mysql::MySqlPoolOptions::new",
    "sqlx::sqlite::SqlitePoolOptions::new",
    "sqlx::any::AnyPoolOptions::new",
    "sqlx::pool::PoolOptions::new",
    "sqlx::PgPoolOptions::new",
    "sqlx::MySqlPoolOptions::new",
    "sqlx::SqlitePoolOptions::new",
    "sqlx::AnyPoolOptions::new",
    "sqlx::PoolOptions::new",
    "PgPoolOptions::new",
    "MySqlPoolOptions::new",
    "SqlitePoolOptions::new",
    "AnyPoolOptions::new",
    "sqlx::PgPool::connect",
    "sqlx::PgPool::connect_lazy",
    "sqlx::postgres::PgPool::connect",
    "sqlx::postgres::PgPool::connect_lazy",
    "sqlx::MySqlPool::connect",
    "sqlx::MySqlPool::connect_lazy",
    "sqlx::mysql::MySqlPool::connect",
    "sqlx::mysql::MySqlPool::connect_lazy",
    "sqlx::SqlitePool::connect",
    "sqlx::SqlitePool::connect_lazy",
    "sqlx::sqlite::SqlitePool::connect",
    "sqlx::sqlite::SqlitePool::connect_lazy",
    "sqlx::AnyPool::connect",
    "sqlx::AnyPool::connect_lazy",
    "sqlx::any::AnyPool::connect",
    "sqlx::any::AnyPool::connect_lazy",
    "sqlx::PgConnection::connect",
    "sqlx::postgres::PgConnection::connect",
    "sqlx::MySqlConnection::connect",
    "sqlx::mysql::MySqlConnection::connect",
    "sqlx::SqliteConnection::connect",
    "sqlx::sqlite::SqliteConnection::connect",
    "diesel::PgConnection::establish",
    "diesel::pg::PgConnection::establish",
    "diesel::MysqlConnection::establish",
    "diesel::mysql::MysqlConnection::establish",
    "diesel::SqliteConnection::establish",
    "diesel::sqlite::SqliteConnection::establish",
    "diesel_async::AsyncPgConnection::establish",
    "diesel_async::AsyncMysqlConnection::establish",
    "r2d2::Pool::new",
    "r2d2::Pool::builder",
    "diesel::r2d2::Pool::new",
    "diesel::r2d2::Pool::builder",
    "bb8::Pool::builder",
    "deadpool::managed::Pool::builder",
    "redis::Client::open",
    "redis::cluster::ClusterClient::new",
    "redis::cluster::ClusterClient::builder",
    "tokio_postgres::connect",
    "mongodb::Client::with_uri_str",
    "mongodb::Client::with_options",
];

static PREFILTER_AC: LazyLock<Option<AhoCorasick>> = LazyLock::new(|| AhoCorasick::new(PREFILTER).ok());

pub(super) fn prefilter_matches(parsed: &ParsedFile) -> bool {
    PREFILTER_AC.as_ref().is_some_and(|ac| ac.is_match(parsed.bytes()))
}

pub(super) fn heavy_label(parsed: &ParsedFile, call: Node<'_>, scopes: &RustScopes) -> Option<String> {
    let function = function_node(call)?;
    if function.kind() == "field_expression" {
        return None;
    }
    let label = callee(parsed, call);
    scopes.for_node(call).matches_any(&label, HEAVYWEIGHT).then_some(label)
}
