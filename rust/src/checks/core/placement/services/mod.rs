use std::path::Path;

use tree_sitter::Node;

use crate::checks::core::placement::common::{base_name, finding, parent_parts};
use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::clients::tables::{ClientImport, client_table, library_names};
use crate::contract::{contract_relative, load_contract, matches_glob};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{ParsedFile, line_of};

#[cfg(test)]
mod tests;

const CHECK_ID: &str = "STR-6";
const SERVICES_DIRECTORY: &str = "services";
const COMPOSITION_ROOTS: &str =
    "main.py __main__.py app.py main.ts index.ts server.ts main.js index.js server.js main.rs lib.rs";
const RUST_CLIENT_CRATES: &str = "async_openai diesel hyper lapin lettre mongodb postgres rdkafka redis reqwest rusqlite sqlx surf tokio_postgres tonic ureq";
const RUST_CLIENT_PREFIXES: &[&str] = &["aws_sdk_", "google_cloud_"];
const TEST_MARKER_KINDS: &[&str] = &["attribute_item", "inner_attribute_item"];
const ATTRIBUTE_TRAVERSAL_KINDS: &[&str] = &[
    "attribute_item",
    "inner_attribute_item",
    "line_comment",
    "block_comment",
    "doc_comment",
];

pub(crate) const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "Service Placement",
    summary: concat!(
        "Files importing an external-system client library (HTTP, cloud SDK, database, broker, LLM, mail) ",
        "outside a services/ folder. Tests, composition roots, and type-only imports are exempt."
    ),
    languages: CheckLanguages::All,
    run: check_service_location,
};

fn matches_dir(path: &str, entry: &str, root_dir: Option<&str>) -> bool {
    let cleaned = entry.trim().trim_matches('/');
    if cleaned.is_empty() {
        return false;
    }
    if !cleaned.contains('/') && !cleaned.contains('*') {
        return parent_parts(path).contains(&cleaned);
    }
    matches_glob(&contract_relative(path, root_dir), cleaned)
}

fn is_in_service_dir(path: &str) -> bool {
    if parent_parts(path).contains(&SERVICES_DIRECTORY) {
        return true;
    }
    let Ok(contract) = load_contract(Some(Path::new(path))) else {
        return false;
    };
    contract
        .service_dirs
        .iter()
        .any(|entry| matches_dir(path, entry, contract.root_dir.as_deref()))
}

fn excluded_file(parsed: &ParsedFile) -> bool {
    parsed.is_test
        || COMPOSITION_ROOTS
            .split_whitespace()
            .any(|root| root == base_name(&parsed.path))
        || parent_parts(&parsed.path).contains(&SERVICES_DIRECTORY)
}

fn client_finding(parsed: &ParsedFile, clients: Vec<ClientImport>) -> Vec<Finding> {
    if clients.is_empty() || is_in_service_dir(&parsed.path) {
        return Vec::new();
    }
    let line = clients.iter().map(|client| client.line).min().unwrap_or(1);
    let message = format!(
        "imports external-system client library {} outside a services/ folder; wrap it in a service under services/ and build it in the composition root",
        library_names(&clients)
    );
    vec![finding(&parsed.path, line, CHECK_ID, Severity::Warning, message)]
}

fn is_test_marker(attribute: &str) -> bool {
    let compact: String = attribute
        .chars()
        .filter(|character| !character.is_whitespace())
        .collect();
    compact.starts_with("#[test]")
        || compact.ends_with("::test]")
        || compact.contains("::test(")
        || (compact.contains("cfg(") && compact.contains("test") && !compact.contains("not(test)"))
}

fn has_test_attribute(parsed: &ParsedFile, item: Node<'_>) -> bool {
    let mut previous = item.prev_named_sibling();
    while let Some(attribute) = previous {
        let kind = attribute.kind();
        if TEST_MARKER_KINDS.contains(&kind) && is_test_marker(parsed.node_text(attribute)) {
            return true;
        }
        if !ATTRIBUTE_TRAVERSAL_KINDS.contains(&kind) {
            return false;
        }
        previous = attribute.prev_named_sibling();
    }
    false
}

fn inside_test_code(parsed: &ParsedFile, node: Node<'_>) -> bool {
    let mut current = Some(node);
    while let Some(item) = current {
        if has_test_attribute(parsed, item) {
            return true;
        }
        current = item.parent();
    }
    false
}

fn rust_client_crate(argument: &str) -> Option<String> {
    let first = argument.trim().trim_start_matches("::").split("::").next()?.trim();
    let known = RUST_CLIENT_CRATES.split_whitespace().any(|name| name == first)
        || RUST_CLIENT_PREFIXES.iter().any(|prefix| first.starts_with(*prefix));
    known.then(|| first.to_string())
}

fn rust_clients(parsed: &ParsedFile) -> Vec<ClientImport> {
    parsed
        .nodes_of(&["use_declaration"])
        .into_iter()
        .filter(|declaration| !inside_test_code(parsed, *declaration))
        .filter_map(|declaration| {
            let argument = declaration.child_by_field_name("argument")?;
            let client = rust_client_crate(parsed.node_text(argument))?;
            Some(ClientImport {
                line: line_of(declaration),
                client,
            })
        })
        .collect()
}

fn rust_service_location(parsed: &ParsedFile) -> Vec<Finding> {
    if excluded_file(parsed) {
        return Vec::new();
    }
    client_finding(parsed, rust_clients(parsed))
}

pub(crate) fn check_service_location(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.language.is_rust() {
        return rust_service_location(parsed);
    }
    let Some(table) = client_table(parsed.language.as_str()) else {
        return Vec::new();
    };
    let name = base_name(&parsed.path);
    if excluded_file(parsed) || name.ends_with(".d.ts") || name.contains(".stories.") {
        return Vec::new();
    }
    client_finding(parsed, table.clients(parsed))
}
