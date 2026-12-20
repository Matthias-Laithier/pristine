use super::super::lifecycle::check_resource_lifecycle as resources;
use crate::checks::boundaries::backend::test_support::{ABSOLUTE_CRATE_PATHS, NON_LIBRARY_PATHS_EXEMPT, lines, rust};

const LOCAL_CLIENT_BUILDER_EXEMPT: &str = r#"struct ClientBuilder;
fn run() {
    for _ in 0..2 {
        let _ = ClientBuilder::new();
    }
}
"#;

const NESTED_MOD_IMPORT_ISOLATION: &str = r#"mod other {
    use reqwest::Client;
    pub fn make() -> Client { Client::new() }
}
fn outer() {
    for _ in 0..2 {
        let _ = Client::new();
    }
}
"#;

const BARE_ALIASED_TOKIO_POSTGRES_CONNECT: &str = r#"use tokio_postgres::connect as pg_connect;
async fn run() {
    for _ in 0..2 {
        let _ = pg_connect("<SECRET>://localhost", tokio_postgres::NoTls).await;
    }
}
"#;

const OUTER_IMPORT_DOES_NOT_LEAK_TO_INNER_MOD: &str = r#"use reqwest::Client;
mod inner {
    struct Client;
    impl Client {
        fn new() -> Self { Self }
    }
    pub fn run() {
        for _ in 0..2 {
            let _ = Client::new();
        }
    }
}
mod inner_without_local {
    pub fn run() {
        for _ in 0..2 {
            let _ = Client::new();
        }
    }
}
"#;

const INNER_IMPORT_SCOPED_TO_INNER_MOD: &str = r#"mod inner {
    use reqwest::Client;
    pub fn run() {
        for _ in 0..2 {
            let _ = Client::new();
        }
    }
}
fn outer() {
    for _ in 0..2 {
        let _ = Client::new();
    }
}
"#;

const REQWEST_STATUS_ONLY_RESOURCE: &str = r#"use reqwest::StatusCode;
fn make_local_clients() -> StatusCode {
    for _ in 0..2 {
        let _ = Client::new();
    }
    StatusCode::OK
}
"#;

const ALIASED_REQWEST_AND_LOCAL_CLIENT: &str = r#"use axum::extract::State;
use reqwest::Client as ReqwestClient;
struct Client;
impl Client {
    fn new(_http: ReqwestClient) -> Self { Self }
}
async fn route_ok(State(http): State<ReqwestClient>) {
    let _ = Client::new(http);
}
async fn route_bad(State(_): State<String>) {
    let _ = ReqwestClient::new();
}
"#;

const GLOB_REQWEST_SHADOWED_BY_LOCAL: &str = r#"use axum::extract::State;
use reqwest::*;
struct Client;
async fn route_local(State(_): State<String>) {
    let _ = Client::new();
}
"#;

#[test]
fn non_library_relative_local_and_aliased_paths_do_not_false_positive() {
    assert!(rust(resources, NON_LIBRARY_PATHS_EXEMPT).is_empty());
    assert!(rust(resources, LOCAL_CLIENT_BUILDER_EXEMPT).is_empty());
    assert!(rust(resources, REQWEST_STATUS_ONLY_RESOURCE).is_empty());
}

#[test]
fn nested_mods_and_bare_aliased_connect_behave_accurately() {
    assert!(rust(resources, NESTED_MOD_IMPORT_ISOLATION).is_empty());
    assert_eq!(lines(&rust(resources, BARE_ALIASED_TOKIO_POSTGRES_CONNECT)), [4]);
}

#[test]
fn per_module_binding_isolation_and_absolute_paths() {
    assert!(rust(resources, OUTER_IMPORT_DOES_NOT_LEAK_TO_INNER_MOD).is_empty());
    assert_eq!(lines(&rust(resources, INNER_IMPORT_SCOPED_TO_INNER_MOD)), [5]);
    assert_eq!(lines(&rust(resources, ABSOLUTE_CRATE_PATHS)), [7]);
}

#[test]
fn aliases_and_globs_respect_local_bindings_for_reqwest() {
    assert_eq!(lines(&rust(resources, ALIASED_REQWEST_AND_LOCAL_CLIENT)), [11]);
    assert!(rust(resources, GLOB_REQWEST_SHADOWED_BY_LOCAL).is_empty());
}
