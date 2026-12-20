use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;
use rustc_hash::FxHashSet;

use crate::checks::core::placement::common::{base_name, finding, parent_parts};
use crate::checks::definitions::{CheckLanguages, FileCheck, FindingScope};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::clients::tables::{ClientImport, ClientTable, client_table, library_names};
use crate::contract::{contract_relative, load_contract, matches_glob};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{Language, ParsedFile};

mod rust;
#[cfg(test)]
mod tests;

const CHECK_ID: &str = "STR-6";
const SERVICES_DIRECTORY: &str = "services";
const COMPOSITION_ROOTS: &[&str] = &[
    "main.py",
    "__main__.py",
    "app.py",
    "main.ts",
    "index.ts",
    "server.ts",
    "main.js",
    "index.js",
    "server.js",
    "main.rs",
    "lib.rs",
];

static PYTHON_CLIENT_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| client_table("python").and_then(|table| package_regex(table.packages, '.')));

static SCRIPT_CLIENT_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| client_table("typescript").and_then(|table| package_regex(table.packages, '/')));

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    anchor: FindingScope::Line,
    title: "Service Placement",
    summary: concat!(
        "Files importing an external-system client library (HTTP, cloud SDK, database, broker, LLM, mail) ",
        "outside a services/ folder. Rust checks use declarations for known client crates. Tests and composition ",
        "roots are exempt, as are type-only imports in languages that distinguish them."
    ),
    languages: CheckLanguages::All,
    run: check_service_location,
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::production(
    "src/orders/handler.rs",
    "use reqwest::Client;\npub fn build() -> Client { Client::new() }\n",
));

fn package_root(package: &str, separator: char) -> &str {
    if separator == '/' && package.starts_with('@') {
        let mut indices = package.match_indices('/');
        let _ = indices.next();
        return indices.next().map_or(package, |(index, _)| &package[..index]);
    }
    package.split(separator).next().unwrap_or(package)
}

fn bounded_part(root: &str) -> String {
    let escaped = regex::escape(root);
    let lead = root
        .bytes()
        .next()
        .is_some_and(|byte| byte.is_ascii_alphanumeric() || byte == b'_');
    let trail = root
        .bytes()
        .last()
        .is_some_and(|byte| byte.is_ascii_alphanumeric() || byte == b'_');
    match (lead, trail) {
        (true, true) => format!(r"\b{escaped}\b"),
        (true, false) => format!(r"\b{escaped}"),
        (false, true) => format!(r"{escaped}\b"),
        (false, false) => escaped,
    }
}

fn package_regex(packages: &FxHashSet<String>, separator: char) -> Option<Regex> {
    let mut roots: Vec<&str> = packages
        .iter()
        .map(|package| package_root(package, separator))
        .collect();
    roots.sort_unstable();
    roots.dedup();
    let parts: Vec<String> = roots.into_iter().map(bounded_part).collect();
    Regex::new(&parts.join("|")).ok()
}

fn matches_regex(regex: &LazyLock<Option<Regex>>, text: &str) -> bool {
    regex.as_ref().is_none_or(|pattern| pattern.is_match(text))
}

fn has_services_parent(path: &str) -> bool {
    Path::new(path)
        .parent()
        .is_some_and(|parent| parent.components().any(|part| part.as_os_str() == SERVICES_DIRECTORY))
}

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
    if has_services_parent(path) {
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
    parsed.is_test || COMPOSITION_ROOTS.contains(&base_name(&parsed.path)) || has_services_parent(&parsed.path)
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

fn rust_service_location(parsed: &ParsedFile) -> Vec<Finding> {
    if excluded_file(parsed) {
        return Vec::new();
    }
    client_finding(parsed, rust::rust_clients(parsed))
}

fn mentions_client_package(parsed: &ParsedFile) -> bool {
    if parsed.language == Language::Python {
        return parsed.text.contains("import") && matches_regex(&PYTHON_CLIENT_RE, &parsed.text);
    }
    (parsed.text.contains("import") || parsed.text.contains("require"))
        && matches_regex(&SCRIPT_CLIENT_RE, &parsed.text)
}

fn non_rust_clients(parsed: &ParsedFile, table: &ClientTable) -> Vec<Finding> {
    let name = base_name(&parsed.path);
    if excluded_file(parsed)
        || name.ends_with(".d.ts")
        || name.contains(".stories.")
        || !mentions_client_package(parsed)
    {
        return Vec::new();
    }
    client_finding(parsed, table.clients(parsed))
}

pub(crate) fn check_service_location(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.language.is_rust() {
        return rust_service_location(parsed);
    }
    let Some(table) = client_table(parsed.language.as_str()) else {
        return Vec::new();
    };
    non_rust_clients(parsed, table)
}
