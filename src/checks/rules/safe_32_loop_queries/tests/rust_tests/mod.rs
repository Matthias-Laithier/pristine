mod binding_regressions;
mod extended;
mod regressions;
mod review_regressions;

use super::super::classify::check_loop_queries as loops;
use crate::checks::boundaries::backend::test_support::{Severity, lines, lines_and_severities, rust, rust_at};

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
