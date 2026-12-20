use super::*;
use crate::checks::testing::suite_a::{lines, parse};

const CONSTRUCTORS: &str = r#"fn production() {
    let client = async_openai::Client::new();
}
#[test]
fn direct() {
    let openai = async_openai::Client::new();
    let configured = async_openai::Client::with_config(config);
    let mistral = mistralai::Client::new();
    let async_mistral = mistralai::async_client::AsyncClient::new();
    let anthropic = anthropic::Client::new();
}
#[cfg(test)]
mod tests {
    fn helper() {
        let client = async_openai::Client::new();
    }
}
"#;

const LOCAL_CLIENTS: &str = r#"fn local() {
    let config = async_openai::Config::new().with_api_base(mock_server.uri());
    let a = async_openai::Client::with_config(config);
    let b = async_openai::Client::with_config(async_openai::Config::new().with_api_base("http://localhost:8000"));
    let c = mistralai::Client::new("http://127.0.0.1:8080");
    let live = anthropic::Client::new();
}
"#;

const REQUESTS: &str = r#"const OPENAI_URL: &str = "https://api.openai.com/v1/chat/completions";
#[test]
fn requests() {
    reqwest::get("https://api.anthropic.com/v1/messages").send().await;
    reqwest::Client::new().post(OPENAI_URL).send().await;
    let client = reqwest::Client::new();
    client.post("https://api.mistral.ai/v1/chat").send().await;
    client.post("https://generativelanguage.googleapis.com/v1/models").send().await;
    client.post(mock_server.uri()).send().await;
    other::get("https://api.openai.com").send().await;
}
fn production() {
    reqwest::get("https://api.openai.com").send().await;
}
"#;

const STRING_FIXTURES: &str = r#"const FIXTURES: &[&str] = &[
    "async_openai::Client::new()",
    "reqwest::get(\\\"https://api.openai.com\\\")",
    "mistralai::Client::new",
];
#[cfg(test)]
mod tests {
    #[test]
    fn fixtures() {
        assert_eq!(FIXTURES.len(), 3);
    }
}
"#;

fn rust(path: &str, source: &str) -> Vec<Finding> {
    check_model_clients_in_tests(&parse(path, Language::Rust, source))
}

#[test]
fn reports_rust_live_client_constructors_in_test_contexts() {
    let found = rust("src/lib.rs", CONSTRUCTORS);
    assert_eq!(lines(&found), [6, 7, 8, 9, 10, 15]);
    assert!(found.iter().all(|finding| finding.severity == Severity::Warning));
    assert_eq!(
        found[0].message,
        "test calls a real model through async_openai; replace the model with a fake that returns scripted outputs, and measure model quality with evals (make eval)"
    );
}

#[test]
fn rust_local_configs_are_exempt_without_hiding_live_clients() {
    assert_eq!(lines(&rust("tests/clients.rs", LOCAL_CLIENTS)), [6]);
}

#[test]
fn reports_reqwest_requests_to_live_model_urls() {
    let found = rust("src/lib.rs", REQUESTS);
    assert_eq!(lines(&found), [4, 5, 7, 8]);
    assert!(found.iter().all(|finding| finding.message.contains("through reqwest;")));
}

#[test]
fn rust_test_files_and_test_modules_are_in_scope() {
    let helper = "fn helper() { async_openai::Client::new(); }\n";
    assert_eq!(lines(&rust("tests/clients.rs", helper)), [1]);
    assert!(rust("src/clients.rs", helper).is_empty());
    let module = "mod tests { fn helper() { anthropic::Client::new(); } }\nmod production { fn f() { anthropic::Client::new(); } }\n";
    assert_eq!(lines(&rust("src/lib.rs", module)), [1]);
    let configured = "#[cfg(test)]\nfn helper() { async_openai::Client::new(); }\n";
    assert_eq!(lines(&rust("src/lib.rs", configured)), [2]);
}

#[test]
fn rust_string_fixtures_and_eval_calls_are_exempt() {
    assert!(
        rust(
            "rust/src/checks/core/values/model_settings_literals/tests.rs",
            STRING_FIXTURES
        )
        .is_empty()
    );
    assert!(rust("evals/tests/clients.rs", CONSTRUCTORS).is_empty());
    assert!(rust("tests/clients.rs", "#[test] fn f() { Client::new(); }\n").is_empty());
}
