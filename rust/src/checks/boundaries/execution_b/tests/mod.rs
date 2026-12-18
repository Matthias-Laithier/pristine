mod python_async;
mod python_traps;
mod script;
mod tenacity;

use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::files::is_test_path;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::ParsedFile;

pub(super) use crate::reports::findings::Severity::{Error as E, Warning as W};
pub(super) use crate::syntax::Language::{self, Python, Rust, Tsx, TypeScript};

macro_rules! case {
    ($check:expr, $path:expr, $language:expr, $source:expr, $expected:expr, $messages:expr) => {{
        let findings = super::run($check, $path, $source, $language);
        assert_eq!(super::line_severity(&findings), $expected);
        super::assert_messages(&findings, &$messages);
    }};
}

pub(super) use case;

#[test]
fn exports_exact_check_metadata() {
    let checks = super::FILE_CHECKS;
    let expected = [
        ("SAFE-23", CheckLanguages::PythonOnly, "Bounded Tenacity Retries"),
        (
            "SAFE-39",
            CheckLanguages::ScriptOnly,
            "TypeScript & JavaScript Async, Runtime, and Type Hygiene",
        ),
        (
            "SAFE-40",
            CheckLanguages::PythonOnly,
            "Python Async Hygiene, Mutable Defaults, Closures, and Legacy Packages",
        ),
        (
            "SAFE-42",
            CheckLanguages::RustOnly,
            "Rust Safety, Panic, and Footgun Hygiene",
        ),
    ];
    assert_eq!(checks.len(), expected.len());
    for (check, (check_id, languages, title)) in checks.iter().zip(expected) {
        assert_eq!(check.check_id, check_id);
        assert_eq!(check.languages, languages);
        assert_eq!(check.title, title);
    }
}

pub(super) fn assert_messages(findings: &[Finding], needles: &[(usize, &str)]) {
    for &(index, needle) in needles {
        let message = &findings[index].message;
        assert!(message.contains(needle), "{message} lacks {needle}");
    }
}

pub(super) fn parse(path: &str, language: Language, source: &str) -> ParsedFile {
    ParsedFile::parse(path.to_string(), language, source.to_string(), is_test_path(path)).expect("source should parse")
}

pub(super) fn run(check: &FileCheck, path: &str, source: &str, language: Language) -> Vec<Finding> {
    (check.run)(&parse(path, language, source))
}

pub(super) fn rust(source: &str) -> Vec<Finding> {
    check_rust("src/service.rs", source)
}

pub(super) fn check_rust(path: &str, source: &str) -> Vec<Finding> {
    run(&super::rust_safety::CHECK, path, source, Rust)
}

pub(super) fn lines(findings: &[Finding]) -> Vec<usize> {
    findings.iter().map(|finding| finding.line).collect()
}

pub(super) fn line_severity(findings: &[Finding]) -> Vec<(usize, Severity)> {
    findings
        .iter()
        .map(|finding| (finding.line, finding.severity))
        .collect()
}
