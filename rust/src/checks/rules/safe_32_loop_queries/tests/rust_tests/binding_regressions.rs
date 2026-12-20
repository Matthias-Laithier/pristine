use super::super::super::classify::check_loop_queries as loops;
use crate::checks::boundaries::backend::test_support::{
    ABSOLUTE_CRATE_PATHS, NON_LIBRARY_PATHS_EXEMPT, Severity, lines, lines_and_severities, rust,
};

const REQWEST_MODULE_IMPORTS: &str = r#"use reqwest::{self, StatusCode};
async fn fetch_all(urls: Vec<&str>, client: reqwest::Client) -> StatusCode {
    for url in urls {
        let _ = client.get(url).send().await;
    }
    StatusCode::OK
}
"#;

const REQWEST_BLOCKING_IMPORT: &str = r#"use reqwest::blocking;
fn fetch_sync(urls: Vec<&str>, client: blocking::Client) {
    for url in urls {
        let _ = client.get(url).send();
    }
}
"#;

const IMPL_METHOD_DOES_NOT_SHADOW_SQLX_GLOB: &str = r#"use sqlx::*;
struct Repo;
impl Repo {
    fn query(&self) {}
}
async fn bad_tx(pool: &PgPool) -> Result<(), Error> {
    let mut tx = pool.begin().await?;
    query("INSERT INTO audit VALUES (1)").execute(&mut *tx).await?;
    Ok(())
}
"#;

const LOCAL_SQLX_MOD_WITH_DIESEL: &str = r#"use diesel::prelude::*;
mod sqlx {
    pub fn query(_: &str) {}
}
fn run(ids: Vec<i32>) {
    for _ in ids {
        sqlx::query("SELECT 1");
    }
}
"#;

const SELF_SQLX_WITH_DIESEL: &str = r#"use diesel::prelude::*;
use self::sqlx;
fn run(ids: Vec<i32>) {
    for _ in ids {
        sqlx::query("SELECT 1");
    }
}
"#;

#[test]
fn reqwest_module_and_blocking_imports_enable_http_loop_detection() {
    assert_eq!(
        lines_and_severities(&rust(loops, REQWEST_MODULE_IMPORTS)),
        [(4, Severity::Warning)]
    );
    assert_eq!(
        lines_and_severities(&rust(loops, REQWEST_BLOCKING_IMPORT)),
        [(4, Severity::Warning)]
    );
}

#[test]
fn non_library_relative_local_and_aliased_paths_do_not_false_positive() {
    assert!(rust(loops, NON_LIBRARY_PATHS_EXEMPT).is_empty());
}

#[test]
fn impl_methods_do_not_shadow_sqlx_glob() {
    assert_eq!(
        lines_and_severities(&rust(loops, IMPL_METHOD_DOES_NOT_SHADOW_SQLX_GLOB)),
        [(7, Severity::Error)]
    );
}

#[test]
fn local_sqlx_shadowing_and_absolute_crate_paths() {
    assert!(rust(loops, LOCAL_SQLX_MOD_WITH_DIESEL).is_empty());
    assert!(rust(loops, SELF_SQLX_WITH_DIESEL).is_empty());
    assert_eq!(lines(&rust(loops, ABSOLUTE_CRATE_PATHS)), [6]);
}
