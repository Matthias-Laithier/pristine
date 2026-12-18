use std::path::Path;

use crate::checks::core::values::model_settings_literals::run;
use crate::files::classification::roles::is_test_path;
use crate::reports::findings::Severity;
use crate::syntax::{Language, ParsedFile};

const STRUCT_SETTINGS: &str = r#"fn build(settings: &Settings) {
    let request = Request {
        model: "gpt-4o".into(),
        temperature: 0.7,
        max_tokens: 1024usize,
        top_p: 0.9,
        frequency_penalty: 0.2,
        presence_penalty: -0.1,
    };
    let builder = Client::new()
        .model("claude-3-5-sonnet")
        .temperature(0.2)
        .max_tokens(512);
    let sampling = Client::new().top_p(0.8).frequency_penalty(0.1).presence_penalty(0.3);
    let configured = Request { model: settings.model.clone(), temperature: settings.temperature };
}"#;
const JSON_SETTINGS: &str = r#"fn payload() {
    let value = serde_json::json!({
        "model": "gpt-4o",
        "temperature": 0.2,
        "max_tokens": 1024,
    });
}"#;
const NEGATIVE_SETTINGS: &str = r#"fn build(settings: &Settings) {
    let ticket = Ticket { model: "support.Ticket".into(), temperature: 4.0 };
    let configured = Request { model: settings.model.clone(), temperature: 0.7 };
    let builder = Client::new().model(settings.model.clone()).temperature(settings.temperature);
    let other = warehouse.model("support.Ticket");
    let neutral = Client::new().temperature(0.0).top_p(1.0).frequency_penalty(0.0).presence_penalty(0.0);
    let payload = serde_json::json!({ "model": "support.Ticket", "temperature": 0.7 });
}"#;
const NEUTRAL_STRUCT: &str = r#"fn neutral() {
    let request = Request {
        model: "gpt-4o".into(),
        temperature: 0.0,
        top_p: 1.0,
        frequency_penalty: 0.0,
        presence_penalty: 0.0,
    };
}"#;
const TEST_SCOPES: &str = r#"#[cfg(test)]
mod tests { fn f() { let _ = Client::new().model("gpt-4o"); } }
#[test]
fn test_f() { let _ = Client::new().model("gpt-4o"); }
mod tests { fn f() { let _ = Client::new().model("gpt-4o"); } }
fn production() {
    let _ = Client::new().model("gpt-4o");
}"#;
const CONST_TABLES: &str = r#"const PREFIXES: &[&str] = &["gpt-", "claude-"];
const DEFAULT: Request = Request { model: "gpt-4o".into(), temperature: 0.7 };
fn production() {
    let _ = Client::new().model("gpt-4o");
}"#;
const SELF_SOURCES: &[&str] = &[
    include_str!("../mod.rs"),
    include_str!("../python.rs"),
    include_str!("../bindings/mod.rs"),
    include_str!("../bindings/declarations.rs"),
    include_str!("../bindings/resolvers.rs"),
    include_str!("mod.rs"),
    include_str!("options.rs"),
];

fn parsed(path: &str, source: &str) -> ParsedFile {
    ParsedFile::parse(
        path.to_string(),
        Language::Rust,
        source.to_string(),
        is_test_path(Path::new(path)),
    )
    .expect("Rust source parses")
}

fn lines(path: &str, source: &str) -> Vec<usize> {
    run(&parsed(path, source))
        .into_iter()
        .map(|finding| finding.line)
        .collect()
}

#[test]
fn rust_struct_and_builder_settings() {
    let expected = [3, 4, 5, 6, 7, 8, 11, 12, 13, 14, 14, 14];
    assert_eq!(lines("src/client.rs", STRUCT_SETTINGS), expected);
    let findings = run(&parsed("src/client.rs", STRUCT_SETTINGS));
    assert!(findings.iter().all(|finding| finding.severity == Severity::Warning));
    assert!(
        findings
            .iter()
            .all(|finding| finding.message.contains("hardcodes a model setting at a call site"))
    );
}

#[test]
fn rust_json_settings() {
    assert_eq!(lines("src/client.rs", JSON_SETTINGS), [3, 4, 5]);
}

#[test]
fn rust_negative_and_neutral_settings() {
    assert!(lines("src/client.rs", NEGATIVE_SETTINGS).is_empty());
    assert_eq!(lines("src/client.rs", NEUTRAL_STRUCT), [3]);
}

#[test]
fn rust_model_id_patterns() {
    for model in [
        "\"o3-mini\"",
        "\"GPT-4o\"",
        "\"command-r\"",
        "\"deepseek-chat\"",
        "r#\"claude-3-5-sonnet\"#",
    ] {
        let source = format!("fn f() {{ let _ = Request {{ model: {model}.into() }}; }}");
        assert_eq!(lines("src/client.rs", &source), [1], "{model}");
    }
}

#[test]
fn rust_config_files_are_exempt() {
    let source = "fn f() { let _ = Request { model: \"gpt-4o\".into() }; }";
    for path in [
        "src/config.rs",
        "src/settings.rs",
        "src/config/client.rs",
        "src/settings/client.rs",
    ] {
        assert!(lines(path, source).is_empty(), "{path}");
    }
}

#[test]
fn rust_test_files_and_scopes_are_exempt() {
    assert!(lines("tests/client.rs", STRUCT_SETTINGS).is_empty());
    assert!(lines("src/client_test.rs", STRUCT_SETTINGS).is_empty());
    assert_eq!(lines("src/client.rs", TEST_SCOPES), [7]);
}

#[test]
fn rust_const_tables_and_self_scan_are_clean() {
    assert_eq!(lines("src/client.rs", CONST_TABLES), [4]);
    for source in SELF_SOURCES {
        assert!(
            lines(
                "rust/src/checks/core/values/model_settings_literals/rust/mod.rs",
                source
            )
            .is_empty()
        );
    }
}
