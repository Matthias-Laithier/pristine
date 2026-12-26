use crate::checks::definitions::{CheckLanguages, FileCheck, FindingScope};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::clients::libraries::{PYTHON_MODEL_CLIENTS, SCRIPT_MODEL_CLIENTS};
use crate::clients::tables::{ClientImport, client_table, library_names};
use crate::files::path_roles::{PYTEST_CONFTEST, is_test_file};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::fields::{child_by_field_with_ids, field_ids};
use crate::syntax::{Language, ParsedFile};
use aho_corasick::AhoCorasick;
use regex::Regex;
use rustc_hash::FxHashMap;
use std::{ffi::OsStr, sync::LazyLock};
use tree_sitter::Node;
mod python;
mod rust;
#[cfg(test)]
mod rust_tests;
mod script;
#[cfg(test)]
mod tests;
const CHECK_ID: &str = "TEST-5";
const MODEL_SURFACE_HINTS: &[&str] = &[
    ".chat.",
    ".fim.",
    ".embeddings.",
    ".ocr.",
    ".agents.",
    ".conversations.",
    ".classifiers.",
    ".messages.",
    ".responses.",
    ".completions.",
    ".generate_content",
];
static MODEL_SURFACE_AC: LazyLock<Option<AhoCorasick>> = LazyLock::new(|| AhoCorasick::new(MODEL_SURFACE_HINTS).ok());
static MODEL_SURFACE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    let pattern = MODEL_SURFACE_HINTS
        .iter()
        .map(|hint| {
            format!(
                "{}{}",
                regex::escape(hint),
                if hint.ends_with('.') { r"\w+" } else { r"\b" }
            )
        })
        .collect::<Vec<_>>()
        .join("|");
    Regex::new(&pattern).ok()
});
static PYTHON_CLIENT_AC: LazyLock<Option<AhoCorasick>> = LazyLock::new(|| {
    AhoCorasick::new(
        PYTHON_MODEL_CLIENTS
            .iter()
            .map(|name| name.split('.').next().unwrap_or("")),
    )
    .ok()
});
static SCRIPT_CLIENT_AC: LazyLock<Option<AhoCorasick>> = LazyLock::new(|| {
    AhoCorasick::new(
        SCRIPT_MODEL_CLIENTS
            .iter()
            .map(|name| name.split('/').next().unwrap_or("")),
    )
    .ok()
});
pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    anchor: FindingScope::Line,
    title: "Live Model Clients in Tests",
    summary: "Test files constructing a real LLM SDK client (Python openai, anthropic, mistralai Mistral, google.generativeai, cohere; JS/TS openai, \
@anthropic-ai/sdk, @mistralai/mistralai) whose API key argument reads the environment, with a model API in use. Evals and type-only imports are exempt. \
Rust test contexts also flag direct async_openai, mistralai and anthropic client construction and reqwest calls to live model APIs, except local mock servers.",
    languages: CheckLanguages::All,
    run: check_model_clients_in_tests,
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::test_file(
    "tests/orders_test.rs",
    "#[test]\nfn live_client() {\n    let _ = async_openai::Client::new();\n}\n",
));
pub(super) fn is_within(module: &str, packages: &[&str], separator: char) -> bool {
    packages.iter().any(|package| {
        module == *package
            || module
                .strip_prefix(package)
                .is_some_and(|rest| rest.starts_with(separator))
    })
}
pub(super) fn all_environment_reads(reads: &[(bool, Option<String>)]) -> (bool, Option<String>) {
    if reads.is_empty() || !reads.iter().all(|(is_env, _)| *is_env) {
        return (false, None);
    }
    (true, reads.iter().find_map(|(_, key)| key.clone()))
}
fn declared_values<'a>(
    parsed: &'a ParsedFile,
    kind: &str,
    name_field: &str,
    value_field: &str,
) -> FxHashMap<String, Vec<Node<'a>>> {
    let ids = field_ids(parsed.language);
    let mut declared: FxHashMap<String, Vec<Node<'a>>> = FxHashMap::default();
    for node in parsed.nodes_of(&[kind]) {
        let (Some(name), Some(value)) = (
            child_by_field_with_ids(node, ids, name_field),
            child_by_field_with_ids(node, ids, value_field),
        ) else {
            continue;
        };
        declared
            .entry(parsed.node_text(name).to_string())
            .or_default()
            .push(value);
    }
    declared
}
fn in_scope(parsed: &ParsedFile) -> bool {
    if !parsed.is_test {
        return false;
    }
    let location = parsed.pure_path();
    let evals = location
        .components()
        .any(|component| component.as_os_str() == OsStr::new("evals"));
    !evals && (is_test_file(location) || location.file_name() == Some(OsStr::new(PYTEST_CONFTEST)))
}
fn live_client_finding(parsed: &ParsedFile, line: usize, key: Option<String>, clients: &[ClientImport]) -> Finding {
    let label = key.map_or_else(|| "an API key".to_string(), |key| format!("the {key} key"));
    let message = format!(
        "test calls a real model through {} with {label} from the environment; replace the model with a fake that returns scripted outputs, and measure model quality with evals (make eval)",
        library_names(clients)
    );
    Finding::code(parsed.path.clone(), line, CHECK_ID, Severity::Warning, message)
}
fn mentions_clients(parsed: &ParsedFile) -> bool {
    let matcher = if parsed.language == Language::Python {
        &PYTHON_CLIENT_AC
    } else {
        &SCRIPT_CLIENT_AC
    };
    matcher.as_ref().is_none_or(|ac| ac.is_match(&parsed.text))
}
fn mentions_model_surface(text: &str) -> bool {
    MODEL_SURFACE_AC.as_ref().is_none_or(|ac| ac.is_match(text))
        && MODEL_SURFACE.as_ref().is_some_and(|surface| surface.is_match(text))
}
pub fn check_model_clients_in_tests(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.language == Language::Rust {
        return rust::findings(parsed);
    }
    if !in_scope(parsed) {
        return Vec::new();
    }
    let Some(table) = client_table(parsed.language.as_str()) else {
        return Vec::new();
    };
    if !mentions_clients(parsed) || !mentions_model_surface(&parsed.text) {
        return Vec::new();
    }
    let clients = table.model_clients(parsed);
    if clients.is_empty() {
        return Vec::new();
    }
    let live = if parsed.language == Language::Python {
        python::live_clients(parsed)
    } else {
        script::live_clients(parsed)
    };
    let Some((line, key)) = live else {
        return Vec::new();
    };
    vec![live_client_finding(parsed, line, key, &clients)]
}
