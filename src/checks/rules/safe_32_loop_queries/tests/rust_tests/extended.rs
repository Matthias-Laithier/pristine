use super::super::super::classify::check_loop_queries as loops;
use crate::checks::boundaries::backend::test_support::{Severity, lines_and_severities, rust};

const DIESEL_REDIS_LOOPS_POSITIVE: &str = r#"use diesel::prelude::*;
use tokio_postgres::Client;
use redis::AsyncCommands;
async fn load(mut conn: PgConnection, pg: Client, mut r: redis::aio::Connection, ids: Vec<i32>) {
    for id in ids {
        let _ = users::table.filter(users::id.eq(id)).first::<User>(&mut conn);
        let _ = users::table.find(id).load::<User>(&mut conn);
        let _ = diesel::sql_query("SELECT 1").get_results::<User>(&mut conn);
        let _ = pg.query_one("SELECT 1", &[&id]).await;
        let _ = r.hgetall(id).await;
        let _ = r.sismember("active", id).await;
    }
}
"#;

const DIESEL_REDIS_LOOPS_NEGATIVE: &str = r#"use diesel::prelude::*;
use redis::AsyncCommands;
use std::sync::atomic::{AtomicUsize, Ordering};
async fn safe(items: &[i32], counter: &AtomicUsize, mut conn: redis::aio::Connection) {
    let mut pipe = redis::pipe();
    for id in items {
        let _ = items.first();
        let _ = counter.load(Ordering::Relaxed);
        pipe.hget("users", id);
    }
    let _: Vec<String> = pipe.query_async(&mut conn).await.unwrap();
}
"#;

const ROUTE_MATERIALIZATION: &str = r#"use axum::{Router, routing::get};
use sqlx::PgPool;
use diesel::prelude::*;
async fn list_all_sqlx(pool: PgPool) {
    let _ = sqlx::query("SELECT * FROM users").fetch_all(&pool).await;
    let _ = sqlx::query_as::<_, User>("SELECT id FROM users ORDER BY id").fetch_all(&pool).await;
    let _ = sqlx::query("SELECT * FROM users LIMIT 50").fetch_all(&pool).await;
    let _ = sqlx::query("SELECT * FROM users WHERE active = true").fetch_all(&pool).await;
    let _ = sqlx::query("SELECT COUNT(*) FROM users").fetch_all(&pool).await;
}
async fn list_all_diesel(mut conn: PgConnection) {
    let _ = users::table.select(User::as_select()).load::<User>(&mut conn);
    let _ = users::table.limit(50).load::<User>(&mut conn);
    let _ = users::table.filter(users::active.eq(true)).load::<User>(&mut conn);
}
async fn non_route(pool: PgPool, mut conn: PgConnection) {
    let _ = sqlx::query("SELECT * FROM users").fetch_all(&pool).await;
    let _ = users::table.load::<User>(&mut conn);
}
fn router() {
    let _ = Router::new()
        .route("/a", get(list_all_sqlx))
        .route("/b", get(list_all_diesel));
}
"#;

const SQLX_TRANSACTIONS: &str = r#"use sqlx::PgPool;
async fn forgotten_commit(pool: &PgPool) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("INSERT INTO audit VALUES (1)").execute(&mut *tx).await?;
    Ok(())
}
async fn forgotten_returning(pool: &PgPool) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    let _ = sqlx::query("INSERT INTO audit VALUES (1) RETURNING id").fetch_one(tx.as_mut()).await?;
    Ok(())
}
async fn committed(pool: &PgPool) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("INSERT INTO audit VALUES (1)").execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(())
}
async fn rolled_back(pool: &PgPool) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM audit").execute(&mut *tx).await?;
    tx.rollback().await?;
    Ok(())
}
async fn read_only(pool: &PgPool) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    let _ = sqlx::query("SELECT 1").fetch_one(&mut *tx).await?;
    Ok(())
}
async fn moved_out(pool: &PgPool) -> Result<sqlx::Transaction<'_, sqlx::Postgres>, sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("INSERT INTO audit VALUES (1)").execute(&mut *tx).await?;
    Ok(tx)
}
"#;

#[test]
fn rust_loops_cover_diesel_tokio_postgres_redis_pipeline_materialization_and_tx() {
    assert_eq!(
        lines_and_severities(&rust(loops, DIESEL_REDIS_LOOPS_POSITIVE)),
        [
            (6, Severity::Error),
            (7, Severity::Error),
            (8, Severity::Error),
            (9, Severity::Error),
            (10, Severity::Error),
            (11, Severity::Error),
        ]
    );
    assert!(rust(loops, DIESEL_REDIS_LOOPS_NEGATIVE).is_empty());
    assert_eq!(
        lines_and_severities(&rust(loops, ROUTE_MATERIALIZATION)),
        [(5, Severity::Warning), (6, Severity::Warning), (12, Severity::Warning),]
    );
    assert_eq!(
        lines_and_severities(&rust(loops, SQLX_TRANSACTIONS)),
        [(3, Severity::Error), (8, Severity::Error)]
    );
}
