pub mod python;
mod rust;

#[cfg(test)]
mod rust_tests;
#[cfg(test)]
mod tests;

use tree_sitter::Node;

use crate::checks::boundaries::data_flow::common::{compact, push_line};
use crate::clients::literals::string_content;

use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{Language, ParsedFile, line_of};

pub const CHECK_ID: &str = "SAFE-37";
const DECLARATION_SUFFIXES: &[&str] = &[".d.ts", ".d.mts", ".d.cts"];
const BACKDOOR_FIX: &str = "inject test dependencies explicitly instead of branching on test-runtime indicators";

const TEST_ENV_KEYS: &[&str] = &["VITEST", "JEST_WORKER_ID", "TESTING", "TEST_MODE"];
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
const ENV_EQ_OPS: &[&str] = &["===", "!==", "==", "!="];
const TEST_VALUES: &[&str] = &["test", "testing"];

pub const TEST_BACKDOORS: FileCheck = FileCheck {
    check_id: CHECK_ID,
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

fn mentions_any(text: &str, markers: &[&str]) -> bool {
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
        scan_script(parsed, &mut findings);
    }
    findings.sort_by_key(|finding| finding.line);
    findings
}

fn env_target<'a>(parsed: &'a ParsedFile, node: Node<'_>) -> Option<&'a str> {
    let object = compact(parsed.text_of(node.child_by_field_name("object")).unwrap_or(""));
    match object.as_ref() {
        "process.env" => Some("process.env"),
        "import.meta.env" => Some("import.meta.env"),
        "globalThis" => Some("globalThis"),
        _ => None,
    }
}

fn env_key(parsed: &ParsedFile, node: Node<'_>) -> Option<String> {
    if node.kind() == "member_expression" {
        return Some(
            parsed
                .text_of(node.child_by_field_name("property"))
                .unwrap_or("")
                .to_string(),
        );
    }
    if node.kind() == "subscript_expression" {
        return string_content(parsed, node.child_by_field_name("index"));
    }
    None
}

fn is_mode_ref(parsed: &ParsedFile, node: Node<'_>) -> bool {
    let Some(object) = env_target(parsed, node) else {
        return false;
    };
    let Some(key) = env_key(parsed, node) else {
        return false;
    };
    (object == "process.env" && key == "NODE_ENV") || (object == "import.meta.env" && key == "MODE")
}

fn is_test_literal(parsed: &ParsedFile, node: Node<'_>) -> bool {
    string_content(parsed, Some(node)).is_some_and(|value| TEST_VALUES.contains(&value.to_lowercase().as_str()))
}

fn direct_label(parsed: &ParsedFile, node: Node<'_>) -> Option<String> {
    let object = env_target(parsed, node)?;
    let key = env_key(parsed, node)?;
    let keys = match object {
        "process.env" => TEST_ENV_KEYS,
        "import.meta.env" => &["VITEST"],
        _ => &["__TEST__"],
    };
    keys.contains(&key.as_str()).then(|| format!("{object}.{key}"))
}

fn mode_test(parsed: &ParsedFile, left: Node<'_>, right: Node<'_>) -> bool {
    (is_mode_ref(parsed, left) && is_test_literal(parsed, right))
        || (is_mode_ref(parsed, right) && is_test_literal(parsed, left))
}

fn scan_comparisons(parsed: &ParsedFile, findings: &mut Vec<Finding>, reported: &mut Vec<usize>) {
    for node in parsed.nodes_of(&["binary_expression"]) {
        let operator = parsed.text_of(node.child_by_field_name("operator")).unwrap_or("");
        if !ENV_EQ_OPS.contains(&operator) {
            continue;
        }
        let (Some(left), Some(right)) = (node.child_by_field_name("left"), node.child_by_field_name("right")) else {
            continue;
        };
        if mode_test(parsed, left, right) {
            push_line(
                findings,
                reported,
                error(parsed, node, "branches on test environment mode"),
            );
        }
    }
}

fn scan_labels(parsed: &ParsedFile, findings: &mut Vec<Finding>, reported: &mut Vec<usize>) {
    for node in parsed.nodes_of(&["member_expression", "subscript_expression"]) {
        let Some(label) = direct_label(parsed, node) else {
            continue;
        };
        let detail = format!("reads test-runtime indicator '{label}'");
        push_line(findings, reported, error(parsed, node, &detail));
    }
}

fn scan_script(parsed: &ParsedFile, findings: &mut Vec<Finding>) {
    let mut reported: Vec<usize> = Vec::new();
    scan_comparisons(parsed, findings, &mut reported);
    scan_labels(parsed, findings, &mut reported);
}
