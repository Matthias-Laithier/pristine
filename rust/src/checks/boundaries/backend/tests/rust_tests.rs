use super::{Check, Severity, lines, lines_and_severities, run_at};
use crate::checks::boundaries::backend::loops::classify::check_loop_queries as loops;
use crate::checks::boundaries::backend::resources::lifecycle::check_resource_lifecycle as resources;
use crate::reports::findings::Finding;
use crate::syntax::Language;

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

const LOOP_POSITIVE: &str = r#"use sqlx::postgres::PgPool;
use redis::Commands;
use reqwest::Client;
async fn load(pool: PgPool, mut conn: redis::Connection, client: Client, ids: Vec<i32>) {
    for id in ids {
        let _ = sqlx::query("SELECT 1").fetch_one(&pool).await;
        let _ = sqlx::query_as::<_, User>("SELECT 1").fetch_one(&pool).await;
        let _ = sqlx::query!("SELECT 1").fetch_one(&pool).await;
        let _ = redis::cmd("GET").query_async(&mut conn).await;
        let _ = conn.hget("key", id).await;
        let _ = client.get("http://localhost").send().await;
    }
    while false {
        let _ = sqlx::query("SELECT 1").fetch_all(&pool).await;
    }
}
"#;

const LOOP_NEGATIVE: &str = r#"use sqlx::postgres::PgPool;
use reqwest::Client;
async fn safe(pool: PgPool, client: Client, ids: Vec<i32>) {
    let _ = sqlx::query("SELECT 1").fetch_one(&pool).await;
    while false {
        let _ = client.get("http://localhost").send().await;
    }
    loop {
        let _ = sqlx::query("SELECT 1").execute(&pool).await;
        break;
    }
    for attempt in 0..3 {
        let _ = sqlx::query("SELECT 1").execute(&pool).await;
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
}
"#;

const LOOP_TEST_SCOPES: &str = r#"use sqlx::postgres::PgPool;
#[cfg(test)]
mod gated {
    fn helper(pool: PgPool) {
        for _ in 0..2 {
            let _ = sqlx::query("SELECT 1").fetch_one(&pool).await;
        }
    }
}
mod tests {
    fn helper(pool: PgPool) {
        for _ in 0..2 {
            let _ = sqlx::query("SELECT 1").fetch_one(&pool).await;
        }
    }
}
#[test]
fn test_handler(pool: PgPool) {
    for _ in 0..2 {
        let _ = sqlx::query("SELECT 1").fetch_one(&pool).await;
    }
}
fn production(pool: PgPool) {
    for _ in 0..2 {
        let _ = sqlx::query("SELECT 1").fetch_one(&pool).await;
    }
}
"#;

fn rust(check: Check, source: &str) -> Vec<Finding> {
    run_at(check, "src/lib.rs", source, Language::Rust)
}

fn rust_at(check: Check, path: &str, source: &str) -> Vec<Finding> {
    run_at(check, path, source, Language::Rust)
}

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
}

#[test]
fn rust_loops_flag_database_redis_and_http_chains_once() {
    assert_eq!(
        lines_and_severities(&rust(loops, LOOP_POSITIVE)),
        [
            (6, Severity::Error),
            (7, Severity::Error),
            (8, Severity::Error),
            (9, Severity::Error),
            (10, Severity::Error),
            (11, Severity::Warning),
            (14, Severity::Error),
        ]
    );
}

#[test]
fn rust_loops_exempt_retry_non_for_http_and_test_scopes() {
    assert!(rust(loops, LOOP_NEGATIVE).is_empty());
    let no_import = "fn f() { for _ in 0..2 { sqlx::query(\"SELECT 1\").fetch_one(&pool).await; } }";
    assert!(rust(loops, no_import).is_empty());
    assert_eq!(lines(&rust(loops, LOOP_TEST_SCOPES)), [25]);
    assert!(rust_at(loops, "tests/loops.rs", LOOP_POSITIVE).is_empty());
}
