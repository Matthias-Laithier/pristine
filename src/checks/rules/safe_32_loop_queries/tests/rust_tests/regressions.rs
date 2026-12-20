use super::super::super::classify::check_loop_queries as loops;
use crate::checks::boundaries::backend::test_support::{
    INCIDENTAL_EXTRACTOR_SUBSTRINGS, Severity, lines_and_severities, rust,
};

const TX_EXEMPTIONS: &str = r#"use sqlx::PgPool;
async fn select_execute(pool: &PgPool) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT 1").execute(&mut *tx).await?;
    Ok(())
}
async fn dynamic_sql(pool: &PgPool, sql: &str) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query(sql).execute(&mut *tx).await?;
    Ok(())
}
async fn custom_executor(pool: &PgPool, stmt: CustomStmt) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    stmt.execute(&mut *tx).await?;
    Ok(())
}
async fn unawaited_write(pool: &PgPool) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    let _fut = sqlx::query("INSERT INTO audit VALUES (1)").execute(&mut *tx);
    Ok(())
}
async fn unrelated_nested_refs(pool: &PgPool) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    async fn inner(mut tx: sqlx::Transaction<'_, sqlx::Postgres>) {
        let _ = sqlx::query("INSERT INTO audit VALUES (1)").execute(&mut *tx).await;
    }
    let _closure = |mut tx: sqlx::Transaction<'_, sqlx::Postgres>| async move {
        let _ = sqlx::query("INSERT INTO audit VALUES (1)").execute(&mut *tx).await;
    };
    let _ = sqlx::query("SELECT 1").fetch_one(&mut *tx).await?;
    Ok(())
}
async fn moved_into_shadow(pool: &PgPool) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("INSERT INTO audit VALUES (1)").execute(&mut *tx).await?;
    let _tx = wrap(tx);
    Ok(())
}
"#;

const TX_SHADOWING_POSITIVES: &str = r#"use sqlx::PgPool;
async fn shadowed_before_commit(pool: &PgPool) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("INSERT INTO audit VALUES (1)").execute(&mut *tx).await?;
    let tx = other_tx();
    tx.commit().await?;
    Ok(())
}
async fn inner_shadow_uncommitted(pool: &PgPool) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    let _ = sqlx::query("SELECT 1").fetch_one(&mut *tx).await?;
    {
        let mut tx = pool.begin().await?;
        sqlx::query("UPDATE audit SET ok = true").execute(&mut *tx).await?;
    }
    tx.commit().await?;
    Ok(())
}
"#;

#[test]
fn safe_32_sqlx_tx_exempts_select_dynamic_custom_unawaited_and_nested_refs() {
    assert!(rust(loops, TX_EXEMPTIONS).is_empty());
}

#[test]
fn safe_32_sqlx_tx_handles_shadowed_bindings_accurately() {
    assert_eq!(
        lines_and_severities(&rust(loops, TX_SHADOWING_POSITIVES)),
        [(3, Severity::Error), (13, Severity::Error)]
    );
}

#[test]
fn route_extractors_ignore_incidental_substring_types_and_match_real_extractors() {
    assert_eq!(
        lines_and_severities(&rust(loops, INCIDENTAL_EXTRACTOR_SUBSTRINGS)),
        [(20, Severity::Warning)]
    );
}
