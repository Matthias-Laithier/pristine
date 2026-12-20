use super::super::lifecycle::check_resource_lifecycle as resources;
use crate::checks::boundaries::backend::test_support::{
    INCIDENTAL_EXTRACTOR_SUBSTRINGS, TEST_ONLY_IMPORTS, lines, rust, rust_at,
};

const RESOURCE_POSITIVE: &str = r#"use reqwest::Client;
use sqlx::postgres::PgPoolOptions;
fn loops() {
    for _ in 0..2 {
        let _ = reqwest::Client::new();
    }
    while false {
        let _ = ClientBuilder::new();
    }
    loop {
        let _ = PgPoolOptions::new();
        let _ = sqlx::pool::PoolOptions::<Postgres>::new();
        break;
    }
}
#[get("/")]
fn route() {
    let _ = redis::Client::open("redis://localhost");
}
async fn extractor(State(state): State<AppState>) {
    let _ = reqwest::Client::builder();
}
"#;

const RESOURCE_NEGATIVE: &str = r#"use reqwest::Client;
use sqlx::postgres::PgPoolOptions;
fn main() {
    let _ = reqwest::Client::new();
    for _ in 0..2 {
        let _ = reqwest::Client::builder();
    }
}
impl Service {
    fn new() {
        let _ = PgPoolOptions::new();
    }
}
fn build_service() {
    for _ in 0..2 {
        let _ = PgPoolOptions::new();
    }
}
static CLIENT: LazyLock<Client> = LazyLock::new(|| {
    for _ in 0..2 {
        let _ = reqwest::Client::new();
    }
    reqwest::Client::new()
});
fn ordinary() {
    let _ = reqwest::Client::new();
}
"#;

const RESOURCE_TEST_SCOPES: &str = r#"use reqwest::Client;
#[cfg(test)]
mod gated {
    fn helper() {
        for _ in 0..2 {
            let _ = reqwest::Client::new();
        }
    }
}
#[test]
fn test_handler() {
    let _ = reqwest::Client::new();
}
mod tests {
    fn helper() {
        let _ = reqwest::Client::new();
    }
}
fn production() {
    for _ in 0..2 {
        let _ = reqwest::Client::new();
    }
}
"#;

const AXUM_ACTIX_RESOURCES_POSITIVE: &str = r#"use axum::{Router, Extension, routing::get};
use actix_web::web;
use mongodb::Client;
use deadpool::managed::Pool;
async fn list_users() {
    let _ = sqlx::PgPool::connect("<SECRET>://localhost/app").await;
}
async fn create_user() {
    let _ = diesel::PgConnection::establish("<SECRET>://localhost/app");
}
async fn with_ext(Extension(_): Extension<String>) {
    let _ = tokio_postgres::connect("<SECRET>://localhost", tokio_postgres::NoTls).await;
}
async fn actix_data(data: web::Data<String>) {
    let _ = Client::with_uri_str("mongodb://localhost").await;
}
#[actix_web::route("/custom", method = "GET")]
async fn actix_attr() {
    let _ = reqwest::blocking::Client::new();
}
async fn actix_registered() {
    let _ = redis::cluster::ClusterClient::new(vec!["redis://127.0.0.1/"]);
}
fn wire() {
    let _ = Router::new()
        .route("/users", get(list_users).post(create_user))
        .route("/inline", get(|| async { let _ = Pool::builder(mgr); }));
    let _ = web::get().to(actix_registered);
}
"#;

const AXUM_ACTIX_RESOURCES_NEGATIVE: &str = r#"use std::sync::OnceLock;
use axum::Router;
static POOL: OnceLock<reqwest::Client> = OnceLock::new();
async fn cached_handler(axum::extract::State(_): axum::extract::State<String>) {
    let _ = POOL.get_or_init(|| reqwest::Client::new());
}
fn ordinary_helper() {
    let _ = sqlx::PgPool::connect("<SECRET>://localhost/app");
    let _ = Pool::builder(mgr);
    let _ = Client::with_uri_str("mongodb://localhost");
}
"#;

#[test]
fn rust_resources_flag_loops_and_http_handlers() {
    assert_eq!(lines(&rust(resources, RESOURCE_POSITIVE)), [5, 8, 11, 12, 18, 21]);
    let create = "fn create() { for _ in 0..2 { reqwest::Client::new(); } }";
    assert_eq!(lines(&rust(resources, create)), [1]);
}

#[test]
fn rust_resources_exempt_startup_and_test_scopes() {
    assert!(rust(resources, RESOURCE_NEGATIVE).is_empty());
    assert_eq!(lines(&rust(resources, RESOURCE_TEST_SCOPES)), [21]);
    assert!(rust_at(resources, "tests/resources.rs", RESOURCE_POSITIVE).is_empty());
    assert!(rust(resources, TEST_ONLY_IMPORTS).is_empty());
}

#[test]
fn rust_resources_cover_axum_actix_and_extended_pools() {
    assert_eq!(
        lines(&rust(resources, AXUM_ACTIX_RESOURCES_POSITIVE)),
        [6, 9, 12, 15, 19, 22, 27]
    );
    assert!(rust(resources, AXUM_ACTIX_RESOURCES_NEGATIVE).is_empty());
}

#[test]
fn route_extractors_ignore_incidental_substring_types_and_match_real_extractors() {
    assert_eq!(lines(&rust(resources, INCIDENTAL_EXTRACTOR_SUBSTRINGS)), [19]);
}
