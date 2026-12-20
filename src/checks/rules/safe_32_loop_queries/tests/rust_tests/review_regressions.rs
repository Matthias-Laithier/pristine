use super::super::super::classify::check_loop_queries as loops;
use crate::checks::boundaries::backend::test_support::{Severity, TEST_ONLY_IMPORTS, lines_and_severities, rust};

const REQWEST_STATUS_CODE_AND_CHANNEL_SEND: &str = r#"use reqwest::StatusCode;
use reqwest::Client;
async fn status_only_and_channel_send(items: Vec<i32>, tx: mpsc::Sender<i32>, client: Client) -> StatusCode {
    for item in items {
        let _ = tx.send(item).await;
        let _ = client.get("http://localhost").send().await;
    }
    StatusCode::OK
}
"#;

const REDIS_PIPELINE_EXEC_IN_LOOP: &str = r#"use redis::AsyncCommands;
async fn bad_pipe(ids: Vec<i32>, mut conn: redis::aio::Connection) {
    let mut pipe = redis::pipe();
    for id in ids {
        pipe.hget("users", id);
        let _: Vec<String> = pipe.query_async(&mut conn).await.unwrap();
        let _: () = pipe.exec_async(&mut conn).await.unwrap();
    }
}
"#;

const SQLX_IMPORTED_QUERY_DIRECT_EXEC_AND_DROP: &str = r#"use axum::{Router, routing::get};
use sqlx::{Executor, PgPool, query};
async fn route_bare_query(pool: PgPool) {
    let _ = query("SELECT * FROM users").fetch_all(&pool).await;
}
async fn tx_bare_query_and_drop(pool: &PgPool) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    query("INSERT INTO audit VALUES (1)").execute(&mut *tx).await?;
    drop(tx);
    Ok(())
}
async fn tx_direct_execute_and_std_drop(pool: &PgPool) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    tx.execute("INSERT INTO audit VALUES (1)").await?;
    std::mem::drop(tx);
    Ok(())
}
async fn tx_direct_select_execute(pool: &PgPool) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    tx.execute("SELECT 1").await?;
    Ok(())
}
fn wire() {
    let _ = Router::new().route("/users", get(route_bare_query));
}
"#;

const GLOB_SQLX_AND_ALIAS: &str = r#"use axum::{Router, routing::get};
use sqlx::*;
async fn route_glob(pool: PgPool) {
    let _ = query("SELECT * FROM users").fetch_all(&pool).await;
}
async fn tx_glob(pool: &PgPool) -> Result<(), Error> {
    let mut tx = pool.begin().await?;
    query("INSERT INTO audit VALUES (1)").execute(&mut *tx).await?;
    Ok(())
}
fn wire() {
    let _ = Router::new().route("/g", get(route_glob));
}
"#;

#[test]
fn test_only_imports_do_not_activate_prod_rules() {
    assert!(rust(loops, TEST_ONLY_IMPORTS).is_empty());
}

#[test]
fn reqwest_status_code_and_channel_send_do_not_false_positive() {
    assert_eq!(
        lines_and_severities(&rust(loops, REQWEST_STATUS_CODE_AND_CHANNEL_SEND)),
        [(6, Severity::Warning)]
    );
}

#[test]
fn redis_pipeline_exec_inside_loop_is_flagged_while_queuing_is_exempt() {
    assert_eq!(
        lines_and_severities(&rust(loops, REDIS_PIPELINE_EXEC_IN_LOOP)),
        [(6, Severity::Error), (7, Severity::Error)]
    );
}

#[test]
fn sqlx_imported_query_direct_tx_execute_and_drop_are_detected() {
    assert_eq!(
        lines_and_severities(&rust(loops, SQLX_IMPORTED_QUERY_DIRECT_EXEC_AND_DROP)),
        [(4, Severity::Warning), (7, Severity::Error), (13, Severity::Error)]
    );
}

#[test]
fn aliases_and_globs_respect_local_bindings_for_sqlx() {
    assert_eq!(
        lines_and_severities(&rust(loops, GLOB_SQLX_AND_ALIAS)),
        [(4, Severity::Warning), (7, Severity::Error)]
    );
}
