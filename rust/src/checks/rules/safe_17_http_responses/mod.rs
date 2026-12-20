mod python;
mod python_bindings;
mod rust;
mod rust_clients;
mod scripts;

#[cfg(test)]
mod tests;

use rustc_hash::{FxHashMap, FxHashSet};

use crate::checks::boundaries::execution_a::common;
use crate::checks::definitions::{CheckLanguages, FileCheck, FindingScope};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{Language, ParsedFile};

const CHECK_ID: &str = "SAFE-17";
const PYTHON_LIBS: &[&str] = &["requests", "httpx", "aiohttp"];
const PYTHON_BODY_TOKENS: &[&str] = &["json", "text", "content"];
const SCRIPT_BODY_TOKENS: &[&str] = &["json", "text", "arrayBuffer", "blob"];
const RUST_LIBS: &[&str] = &["reqwest", "ureq", "surf"];
const RUST_BODY_TOKENS: &[&str] = &[".json(", ".text(", ".bytes("];
type Clients = FxHashMap<usize, FxHashSet<String>>;
type ScopeReads = FxHashMap<usize, Vec<(String, (usize, String))>>;

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    anchor: FindingScope::Line,
    title: "Unchecked HTTP Responses",
    summary: concat!(
        "Consuming HTTP response bodies without checking status: JS/TS/JSX/TSX fetch responses read via ",
        ".json()/.text()/.arrayBuffer()/.blob() without checking .ok or .status; Python requests/httpx responses ",
        "read via .json()/.text/.content without raise_for_status() or status checks; Rust reqwest responses read via ",
        ".json()/.text()/.bytes() without error_for_status() or status checks. Tests are exempt."
    ),
    languages: CheckLanguages::All,
    run: check_http_responses,
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::production(
    "src/http.rs",
    "async fn load(client: &reqwest::Client, url: &str) -> Result<String, reqwest::Error> {\n    client.get(url).send().await?.text().await\n}\n",
));

fn may_read_http_response(parsed: &ParsedFile) -> bool {
    if parsed.is_test {
        return false;
    }
    match parsed.language {
        Language::Python => {
            PYTHON_LIBS.iter().any(|library| parsed.text.contains(library))
                && PYTHON_BODY_TOKENS.iter().any(|token| parsed.text.contains(token))
        }
        language if language.is_script() => {
            parsed.text.contains("fetch") && SCRIPT_BODY_TOKENS.iter().any(|token| parsed.text.contains(token))
        }
        Language::Rust => {
            RUST_LIBS.iter().any(|library| parsed.text.contains(library))
                && RUST_BODY_TOKENS.iter().any(|token| parsed.text.contains(token))
        }
        _ => false,
    }
}

fn read_findings(
    parsed: &ParsedFile,
    checked: &Clients,
    scope: usize,
    mut reads: Vec<(String, (usize, String))>,
    message: impl Fn(&str, &str) -> String,
) -> Vec<Finding> {
    reads.sort_by(|left, right| left.0.cmp(&right.0));
    reads
        .into_iter()
        .filter(|(name, _)| !checked.get(&scope).is_some_and(|names| names.contains(name)))
        .map(|(name, (line, member))| common::check_finding!(parsed, line, Severity::Error, message(&name, &member)))
        .collect()
}

pub fn check_http_responses(parsed: &ParsedFile) -> Vec<Finding> {
    if !may_read_http_response(parsed) {
        return Vec::new();
    }
    match parsed.language {
        Language::Python => python::python_http_responses(parsed),
        language if language.is_script() => scripts::script_http_responses(parsed),
        Language::Rust => rust::rust_http_responses(parsed),
        _ => Vec::new(),
    }
}
