mod context;
mod python;
mod rust;
mod script;
mod secret_name_words;
mod secret_names;

#[cfg(test)]
mod tests;

use std::sync::LazyLock;

use aho_corasick::AhoCorasick;
use tree_sitter::Node;

use crate::checks::boundaries::data_flow::common::finding_at;
use crate::checks::definitions::{CheckLanguages, FileCheck, FindingScope};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{Language, ParsedFile};

pub(crate) use secret_names::is_secret_env_key;

pub const CHECK_ID: &str = "SAFE-38";
const PYTHON_HINTS: &[&str] = &[
    "getenv",
    "environ",
    "BaseSettings",
    "HTTPException",
    "Response",
    "jsonify",
    "make_response",
    "format_exc",
    "==",
    "!=",
    "random",
    "Path",
    "join",
    "jwt",
    "verify=",
    "ssl=",
    "extractall",
    "md5",
    "sha1",
    "set_cookie",
];
const SCRIPT_HINTS: &[&str] = &[
    "process.env",
    "catch",
    "==",
    "!=",
    "Math.random",
    "join",
    "resolve",
    "rejectUnauthorized",
    "NODE_TLS_REJECT_UNAUTHORIZED",
    "Storage.setItem",
    "addEventListener",
    "createHash",
    "httpOnly",
    "secure",
    "algorithms",
];

static PYTHON_HINTS_AC: LazyLock<Option<AhoCorasick>> = LazyLock::new(|| AhoCorasick::new(PYTHON_HINTS).ok());
static SCRIPT_HINTS_AC: LazyLock<Option<AhoCorasick>> = LazyLock::new(|| AhoCorasick::new(SCRIPT_HINTS).ok());

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    anchor: FindingScope::Line,
    title: "Security Boundary Hygiene",
    summary: "High-precision security boundary defects in production Python and JS/TS/JSX/TSX: hardcoded fallback \
              secret defaults on env reads or BaseSettings, raw exception or traceback exposure in HTTP error \
              responses, non-constant-time secret comparisons and non-cryptographic randomness for security tokens, \
              and unvalidated path traversal joins in route handlers. Rust checks literal secret fallbacks on env reads \
              and weak hashes for sensitive values. Tests, conftest.py, and .d.ts files are exempt.",
    languages: CheckLanguages::All,
    run: check_security_hygiene,
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::production(
    "src/secrets.rs",
    "fn secret() -> String {\n    std::env::var(\"JWT_SECRET\").unwrap_or_else(|_| \"hardcoded-dev-secret\".to_string())\n}\n",
));

pub(super) fn error_finding(parsed: &ParsedFile, node: Node<'_>, message: impl Into<String>) -> Finding {
    finding_at(parsed, node, CHECK_ID, Severity::Error, message)
}

pub(super) fn warning_finding(parsed: &ParsedFile, node: Node<'_>, message: impl Into<String>) -> Finding {
    finding_at(parsed, node, CHECK_ID, Severity::Warning, message)
}

fn may_have_rust_security_hygiene_issue(text: &str) -> bool {
    (text.contains("unwrap_or") && text.contains("env") && text.contains("var") && text.contains('"'))
        || text.contains("md5")
        || text.contains("sha1")
}

fn matches_hints(matcher: &LazyLock<Option<AhoCorasick>>, fallback: &[&str], text: &str) -> bool {
    matcher.as_ref().map_or_else(
        || fallback.iter().any(|token| text.contains(token)),
        |ac| ac.is_match(text),
    )
}

fn may_have_security_hygiene_issue(parsed: &ParsedFile) -> bool {
    if parsed.is_test
        || secret_names::DECLARATION_SUFFIXES
            .iter()
            .any(|suffix| parsed.path.ends_with(suffix))
    {
        return false;
    }
    let text = &parsed.text;
    if parsed.language == Language::Python {
        return matches_hints(&PYTHON_HINTS_AC, PYTHON_HINTS, text);
    }
    if parsed.language.is_rust() {
        return may_have_rust_security_hygiene_issue(text);
    }
    parsed.language.is_script() && matches_hints(&SCRIPT_HINTS_AC, SCRIPT_HINTS, text)
}

fn python_findings(parsed: &ParsedFile, findings: &mut Vec<Finding>) {
    let bindings = crate::syntax::python_calls::import_bindings_ref(parsed);
    python::scan_python(parsed, bindings, findings);
}

fn check_security_hygiene(parsed: &ParsedFile) -> Vec<Finding> {
    if !may_have_security_hygiene_issue(parsed) {
        return Vec::new();
    }
    let mut findings = Vec::new();
    if parsed.language == Language::Python {
        python_findings(parsed, &mut findings);
    } else if parsed.language.is_rust() {
        rust::scan_rust(parsed, &mut findings);
        findings.sort_by_key(|finding| finding.line);
    } else if parsed.language.is_script() {
        script::scan_script(parsed, &mut findings);
        findings.sort_by_key(|finding| finding.line);
    }
    findings
}
