use crate::checks::definitions::FileCheck;
use crate::reports::findings::Finding;
use crate::syntax::{Language, ParsedFile};

pub(crate) type Expected = &'static [(usize, &'static str)];
pub(crate) type Case = (&'static str, Language, &'static str, Expected);

pub(crate) fn parse(path: &str, language: Language, source: &str) -> ParsedFile {
    let is_test = crate::files::path_roles::is_test_path(std::path::Path::new(path));
    ParsedFile::parse(path.to_string(), language, source.to_string(), is_test).expect("source parses")
}

pub(crate) fn python(source: &str) -> ParsedFile {
    parse("values.py", Language::Python, source)
}

pub(crate) fn rust(source: &str) -> ParsedFile {
    parse("values.rs", Language::Rust, source)
}

pub(crate) fn run_rust_check(check: &FileCheck, source: &str) -> Vec<Finding> {
    let parsed =
        ParsedFile::parse("src/lib.rs".to_string(), Language::Rust, source.to_string(), false).expect("parse rust");
    (check.run)(&parsed)
}

pub(crate) fn finding_lines(findings: &[Finding]) -> Vec<usize> {
    findings.iter().map(|finding| finding.line).collect()
}

pub(crate) fn run_check_at(
    check: &FileCheck,
    path: &str,
    source: &str,
    language: Language,
    is_test: bool,
) -> Vec<Finding> {
    let parsed = ParsedFile::parse(path.to_string(), language, source.to_string(), is_test).expect("source parses");
    (check.run)(&parsed)
}

pub(crate) fn run_python_check(check: &FileCheck, path: &str, source: &str) -> Vec<Finding> {
    run_check_at(check, path, source, Language::Python, false)
}

pub(crate) fn assert_findings(findings: &[Finding], check_id: &str, expected: &[(usize, &str)]) {
    let actual: Vec<(usize, &str)> = findings
        .iter()
        .map(|finding| (finding.line, finding.severity.as_str()))
        .collect();
    assert_eq!(actual, expected, "check {check_id} findings");
    assert!(
        findings.iter().all(|finding| finding.check_id == check_id),
        "all findings carry {check_id}"
    );
}

pub(crate) fn assert_check(parsed: &ParsedFile, check: &FileCheck, expected: &[(usize, &str)]) {
    let findings = (check.run)(parsed);
    assert_findings(&findings, check.check_id, expected);
}

pub(crate) fn assert_cases(check: &FileCheck, cases: &[Case]) {
    for &(path, language, source, expected) in cases {
        let findings = (check.run)(&parse(path, language, source));
        assert_findings(&findings, check.check_id, expected);
    }
}
