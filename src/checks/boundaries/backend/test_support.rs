use crate::reports::findings::Finding;
use crate::syntax::{Language, ParsedFile};

pub use crate::reports::findings::Severity;

pub type Check = fn(&ParsedFile) -> Vec<Finding>;

pub const NON_LIBRARY_PATHS_EXEMPT: &str = r#"use self::{reqwest::Client, redis::cmd};
use my_crate::ClientBuilder as OtherBuilder;
struct PoolOptions;
mod mpsc {
    pub fn unbounded_channel() {}
}
fn run(ids: Vec<i32>) {
    for _ in ids {
        let _ = self::reqwest::Client::new();
        let _ = Client::new();
        let _ = my_crate::ClientBuilder::new();
        let _ = OtherBuilder::new();
        let _ = PoolOptions::new();
        let _ = crate::redis::cmd("KEYS");
        let _ = cmd("KEYS");
        let _ = mpsc::unbounded_channel();
    }
}
"#;

pub const INCIDENTAL_EXTRACTOR_SUBSTRINGS: &str = r#"use axum::Router;
use actix_web::web;
use sqlx::PgPool;
async fn incidental(
    _state: AppState<Config>,
    _query: ParsedQuery<Filter>,
    _path: MyPath<i64>,
    _json: CustomJson<Payload>,
    _req: MyHttpRequest,
    _data: UserData<usize>,
    _ext: MyExtension<Ctx>,
    _vec: Vec<State<Config>>,
    pool: PgPool,
) {
    let _ = reqwest::Client::new();
    let _ = sqlx::query("SELECT * FROM users").fetch_all(&pool).await;
}
async fn real_optional_extractor(_body: Option<Json<Payload>>, pool: PgPool) {
    let _ = reqwest::Client::new();
    let _ = sqlx::query("SELECT * FROM users").fetch_all(&pool).await;
}
"#;

pub const TEST_ONLY_IMPORTS: &str = r#"#[cfg(test)]
mod tests {
    use reqwest::Client;
    use sqlx::PgPool;
}
fn prod_loop(items: Vec<i32>, tx: Channel<i32>) {
    for item in items {
        let _ = Client::new();
        let _ = tx.send(item);
    }
}
"#;

pub const ABSOLUTE_CRATE_PATHS: &str = r#"use diesel::PgConnection;
mod sqlx {}
mod reqwest {}
fn run() {
    for _ in 0..2 {
        ::sqlx::query("SELECT 1");
        let _ = ::reqwest::Client::new();
    }
}"#;

pub fn parse(path: &str, source: &str, language: Language) -> ParsedFile {
    ParsedFile::parse(
        path.to_string(),
        language,
        source.to_string(),
        crate::files::is_test_path(path),
    )
    .expect("source should parse")
}

pub fn run_at(check: Check, path: &str, source: &str, language: Language) -> Vec<Finding> {
    check(&parse(path, source, language))
}

pub fn py(check: Check, source: &str) -> Vec<Finding> {
    run_at(check, "app/api.py", source, Language::Python)
}

pub fn py_at(check: Check, path: &str, source: &str) -> Vec<Finding> {
    run_at(check, path, source, Language::Python)
}

pub fn ts(check: Check, source: &str) -> Vec<Finding> {
    run_at(check, "src/service.ts", source, Language::TypeScript)
}

pub fn rust(check: Check, source: &str) -> Vec<Finding> {
    run_at(check, "src/lib.rs", source, Language::Rust)
}

pub fn rust_at(check: Check, path: &str, source: &str) -> Vec<Finding> {
    run_at(check, path, source, Language::Rust)
}

pub fn lines(findings: &[Finding]) -> Vec<usize> {
    findings.iter().map(|finding| finding.line).collect()
}

pub fn lines_and_severities(findings: &[Finding]) -> Vec<(usize, Severity)> {
    findings
        .iter()
        .map(|finding| (finding.line, finding.severity))
        .collect()
}
