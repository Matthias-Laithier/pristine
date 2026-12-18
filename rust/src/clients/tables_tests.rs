use super::*;
use crate::clients::test_support::{python, typescript};

fn has_client(clients: &[ClientImport], name: &str, line: usize) -> bool {
    clients
        .iter()
        .any(|client| client.client == name && client.line == line)
}

#[test]
fn python_table_matches_imports_and_injections() {
    let parsed = python(
        "a.py",
        "import httpx\nhttpx.get('/x')\nasync def run(client: httpx.AsyncClient) -> None:\n    await client.get('/y')\n",
    );
    let clients = client_table("python").expect("table").clients(&parsed);
    assert!(has_client(&clients, "httpx", 1));
    assert!(has_client(&clients, "httpx", 3));
}

#[test]
fn model_clients_are_limited_to_model_packages() {
    let parsed = python(
        "a.py",
        "from openai import OpenAI\nfrom httpx import Client\nOpenAI()\nClient()\n",
    );
    let table = client_table("python").expect("table");
    let models: Vec<String> = table
        .model_clients(&parsed)
        .into_iter()
        .map(|client| client.client)
        .collect();
    assert_eq!(models, vec!["openai"]);
    let clients: Vec<String> = table.clients(&parsed).into_iter().map(|client| client.client).collect();
    assert!(clients.contains(&"openai".to_string()));
    assert!(clients.contains(&"httpx".to_string()));
}

#[test]
fn script_table_matches_scoped_and_unscoped_packages() {
    let parsed = typescript(
        "a.ts",
        "import { S3Client } from '@aws-sdk/client-s3';\nnew S3Client({});\nimport axios from 'axios';\naxios.get('/x');\n",
    );
    let clients = client_table("typescript").expect("table").clients(&parsed);
    assert!(clients.iter().any(|client| client.client == "@aws-sdk"));
    assert!(clients.iter().any(|client| client.client == "axios"));
    assert!(client_table("tsx").is_some());
    assert!(client_table("javascript").is_some());
    assert!(client_table("rust").is_none());
}

#[test]
fn package_of_prefers_exact_then_longest_separator_prefix() {
    let table = client_table("python").expect("table");
    let packages: FxHashSet<String> = ["mistralai".to_string(), "mistralai.Mistral".to_string()]
        .into_iter()
        .collect();
    assert_eq!(
        table.package_of("mistralai.Mistral", &packages).as_deref(),
        Some("mistralai.Mistral")
    );
    assert_eq!(
        table.package_of("mistralai.client.Mistral", &packages).as_deref(),
        Some("mistralai")
    );
    assert_eq!(table.package_of("unknown.thing", &packages), None);
}

#[test]
fn library_names_are_sorted_and_unique() {
    let clients = vec![
        ClientImport {
            line: 1,
            client: "httpx".to_string(),
        },
        ClientImport {
            line: 2,
            client: "openai".to_string(),
        },
        ClientImport {
            line: 3,
            client: "httpx".to_string(),
        },
    ];
    assert_eq!(library_names(&clients), "httpx, openai");
}
