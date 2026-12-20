pub mod python;
mod rust;
mod script;

#[cfg(test)]
mod rust_tests;
#[cfg(test)]
mod tests;

use tree_sitter::Node;

use crate::checks::definitions::{CheckLanguages, FileCheck, FindingScope};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{Language, ParsedFile, line_of};

pub const CHECK_ID: &str = "SAFE-37";
const DECLARATION_SUFFIXES: &[&str] = &[".d.ts", ".d.mts", ".d.cts"];
const BACKDOOR_FIX: &str = "inject test dependencies explicitly instead of branching on test-runtime indicators";

const RUST_TEST_ENV_KEYS: &[&str] = &[
    "PYTEST_CURRENT_TEST",
    "TESTING",
    "TEST_MODE",
    "IS_TEST",
    "UNIT_TEST",
    "IN_TEST",
    "VITEST",
    "JEST_WORKER_ID",
    "DISABLE_AUTH",
    "SKIP_AUTH",
    "BYPASS_AUTH",
    "FAKE_AUTH",
    "MOCK_MODE",
];

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    anchor: FindingScope::Line,
    title: "Test-Mode Backdoors in Production Code",
    summary: "Production code branching on test-runtime indicators: Python sys.modules checks for \
              pytest/unittest/_pytest, reads of PYTEST_CURRENT_TEST/TESTING/TEST_MODE/IS_TEST/UNIT_TEST/IN_TEST, or \
              ENV/APP_ENV/ENVIRONMENT/NODE_ENV comparisons to test/testing; JS/TS/JSX/TSX process.env.NODE_ENV or \
              import.meta.env.MODE comparisons to test, and reads of \
              process.env.VITEST/JEST_WORKER_ID/TESTING/TEST_MODE, import.meta.env.VITEST, or globalThis.__TEST__; \
              Rust test/auth-bypass env::var/var_os/option_env! reads and cfg!(test) branches in production functions. \
              Tests, conftest.py, and .d.ts files are exempt.",
    languages: CheckLanguages::All,
    run: check_test_backdoors,
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::production(
    "src/auth.rs",
    "fn bypass() -> bool {\n    std::env::var(\"BYPASS_AUTH\").is_ok()\n}\n",
));

pub(super) fn error(parsed: &ParsedFile, node: Node<'_>, detail: &str) -> Finding {
    Finding::code(
        parsed.path.clone(),
        line_of(node),
        CHECK_ID,
        Severity::Error,
        format!("{detail}; {BACKDOOR_FIX}"),
    )
}

fn may_have_test_backdoor(parsed: &ParsedFile) -> bool {
    if parsed.is_test || DECLARATION_SUFFIXES.iter().any(|suffix| parsed.path.ends_with(suffix)) {
        return false;
    }
    let text = &parsed.text;
    if parsed.language == Language::Python {
        return mentions_any(text, &["modules", "environ", "getenv"]) && mentions_any(text, &["test", "TEST"]);
    }
    if parsed.language == Language::Rust {
        return mentions_any(text, RUST_TEST_ENV_KEYS) || (text.contains("cfg") && text.contains("test"));
    }
    parsed.language.is_script()
        && mentions_any(text, &["process.env", "import.meta.env", "__TEST__"])
        && mentions_any(text, &["test", "TEST", "JEST_WORKER_ID"])
}

pub(super) fn mentions_any(text: &str, markers: &[&str]) -> bool {
    markers.iter().any(|marker| text.contains(marker))
}

fn check_test_backdoors(parsed: &ParsedFile) -> Vec<Finding> {
    if !may_have_test_backdoor(parsed) {
        return Vec::new();
    }
    let mut findings = Vec::new();
    if parsed.language == Language::Python {
        python::scan(parsed, &mut findings);
    } else if parsed.language == Language::Rust {
        rust::scan(parsed, &mut findings);
    } else if parsed.language.is_script() {
        script::scan(parsed, &mut findings);
    }
    findings.sort_by_key(|finding| finding.line);
    findings
}
