use super::*;

#[test]
fn client_sets_include_model_clients() {
    assert!(PYTHON_CLIENTS.contains(&"httpx"));
    assert!(PYTHON_CLIENTS.contains(&"openai"));
    assert!(SCRIPT_CLIENTS.contains(&"axios"));
    assert!(SCRIPT_CLIENTS.contains(&"openai"));
}

#[test]
fn entry_points_build_dotted_prefixes() {
    let prefixes = python_entry_prefixes();
    assert!(prefixes.contains("httpx"));
    assert!(prefixes.contains("httpx.AsyncClient"));
    assert!(prefixes.contains("mistralai.client"));
    assert!(prefixes.contains("mistralai.client.Mistral"));
    let script = script_entry_prefixes();
    assert!(script.contains("axios"));
    assert!(script.contains("@aws-sdk/client-s3/S3Client"));
}

#[test]
fn model_client_sets_are_subsets() {
    for client in PYTHON_MODEL_CLIENTS {
        assert!(python_client_set().contains(*client));
    }
    for client in SCRIPT_MODEL_CLIENTS {
        assert!(script_client_set().contains(*client));
    }
    assert!(python_model_client_set().contains("openai"));
}
