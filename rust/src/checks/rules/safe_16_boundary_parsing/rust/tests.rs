use super::super::check_boundary_parsing;
use crate::checks::boundaries::data_flow::common::test_support::parse_rust;
use crate::reports::findings::{Finding, Severity};

fn run(path: &str, source: &str) -> Vec<Finding> {
    let parsed = parse_rust(path, source);
    check_boundary_parsing(&parsed)
}

fn lines(path: &str, source: &str) -> Vec<usize> {
    run(path, source).into_iter().map(|finding| finding.line).collect()
}

#[test]
fn flags_untyped_axum_extractors_but_not_typed_or_library_code() {
    let source = r#"use axum::{Json, extract::Query};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
async fn json(payload: Json<Value>) {}
async fn qualified(payload: axum::Json<serde_json::Value>) {}
async fn nested(payload: axum::extract::Json<Value>) {}
async fn query(query: Query<HashMap<String, String>>) {}
async fn ordered(query: Query<BTreeMap<String, String>>) {}
async fn typed(payload: Json<CreateUserRequest>) {}
async fn typed_query(query: Query<UserQuery>) {}
async fn other_value(payload: Json<model::Value>) {}
fn cli(raw: &str) {
    let value = serde_json::from_str::<Value>(raw).unwrap();
}
"#;
    let findings = run("src/handler.rs", source);
    let lines: Vec<_> = findings.iter().map(|finding| finding.line).collect();
    assert_eq!(lines, [4, 5, 6, 7, 8]);
    assert!(findings.iter().all(|finding| finding.check_id == "SAFE-16"));
    assert!(findings.iter().all(|finding| finding.severity == Severity::Error));
}

#[test]
fn flags_actix_route_json_decoding_into_value() {
    let source = r#"use actix_web::post;
use serde_json::Value;
#[post("/users")]
async fn create(raw: String) {
    let explicit = serde_json::from_str::<Value>(&raw).unwrap();
    let typed: serde_json::Value = serde_json::from_str(&raw).unwrap();
    let sliced = serde_json::from_slice::<Value>(raw.as_bytes()).unwrap();
    let streamed = serde_json::from_reader::<Value>(raw.as_bytes()).unwrap();
    let safe = serde_json::from_str::<CreateUserRequest>(&raw).unwrap();
}
"#;
    assert_eq!(lines("src/handler.rs", source), [5, 6, 7, 8]);
}

#[test]
fn recognizes_every_handler_parameter_marker() {
    let parameters = [
        "State<AppState>",
        "Path<UserId>",
        "Query<Filter>",
        "HeaderMap",
        "Bytes",
        "HttpRequest",
        "Request<Body>",
    ];
    for parameter in parameters {
        let source = format!(
            concat!(
                "use axum::Router;\n",
                "use serde_json::Value;\n",
                "async fn handler(input: {parameter}) {{\n",
                "    let value = serde_json::from_str::<Value>(\"\").unwrap();\n",
                "}}\n"
            ),
            parameter = parameter
        );
        assert_eq!(lines("src/handler.rs", &source), [4], "{parameter}");
    }
}

#[test]
fn accepts_each_web_framework_import() {
    for framework in ["axum", "actix_web", "rocket", "warp"] {
        let source = format!(
            concat!(
                "use {framework}::Router;\n",
                "use serde_json::Value;\n",
                "async fn handler(payload: Json<Value>) {{}}\n"
            ),
            framework = framework
        );
        assert_eq!(lines("src/handler.rs", &source), [3], "{framework}");
    }
}

#[test]
fn flags_qualified_route_attributes_without_imports() {
    let source = r#"use serde_json::Value;
#[actix_web::post("/users")]
async fn create(raw: String) {
    let value = serde_json::from_str::<Value>(&raw).unwrap();
}
"#;
    assert_eq!(lines("src/handler.rs", source), [4]);
}

#[test]
fn exempts_test_files_attributes_and_test_modules() {
    let source = r#"use axum::Json;
use serde_json::Value;
mod tests {
    async fn hidden(payload: Json<Value>) {}
}
"#;
    assert!(lines("src/handler.rs", source).is_empty());
    assert!(lines("tests/handler.rs", source).is_empty());
    let cfg = source.replacen("mod tests", "#[cfg(test)]\nmod tests", 1);
    assert!(lines("src/handler.rs", &cfg).is_empty());
    let attribute = r#"use axum::Json;
use serde_json::Value;
#[test]
fn hidden(payload: Json<Value>) {}
"#;
    assert!(lines("src/handler.rs", attribute).is_empty());
}

#[test]
fn exempts_cli_parsers_and_handlers_without_web_imports() {
    let cli = r#"use serde_json::Value;
fn parse(raw: &str) -> Value {
    serde_json::from_str::<Value>(raw).unwrap()
}
fn typed(raw: &str) -> serde_json::Value {
    serde_json::from_str(raw).unwrap()
}
"#;
    assert!(lines("src/schema.rs", cli).is_empty());
    let no_import = r#"use serde_json::Value;
async fn handler(payload: Json<Value>) {}
"#;
    assert!(lines("src/handler.rs", no_import).is_empty());
    assert!(lines("src/handler.rs", "fn main() {}\n").is_empty());
}
