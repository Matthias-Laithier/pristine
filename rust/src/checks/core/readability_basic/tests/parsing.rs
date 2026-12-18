use crate::checks::definitions::FileCheck;
use crate::reports::findings::Finding;
use crate::syntax::{Language, ParsedFile};

pub(super) type Expected = &'static [(usize, &'static str)];
pub(super) type Case = (&'static str, Language, &'static str, Expected);

pub(super) const THREE_LEVELS: &str = "def ship(orders):\n    for order in orders:\n        if order.paid:\n            with lock(order):\n                send(order)\n";
pub(super) const PYTHON_CHAIN: &str = "def route(event):\n    if event.type == 'paid':\n        settle(event)\n    elif event.type is Kind.FAILED:\n        retry(event)\n    elif event.type == 3 or event.type == -4:\n        reopen(event)\n";

pub(super) fn parse(path: &str, language: Language, source: &str) -> ParsedFile {
    ParsedFile::parse(path.to_string(), language, source.to_string(), false).expect("source parses")
}

pub(super) fn python(source: &str) -> ParsedFile {
    parse("values.py", Language::Python, source)
}

pub(super) fn rust(source: &str) -> ParsedFile {
    parse("values.rs", Language::Rust, source)
}

pub(super) fn assert_findings(findings: &[Finding], check_id: &str, expected: &[(usize, &str)]) {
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

pub(super) fn assert_check(parsed: &ParsedFile, check: &FileCheck, expected: &[(usize, &str)]) {
    let findings = (check.run)(parsed);
    assert_findings(&findings, check.check_id, expected);
}

pub(super) fn assert_cases(check: &FileCheck, cases: &[Case]) {
    for &(path, language, source, expected) in cases {
        let findings = (check.run)(&parse(path, language, source));
        let actual: Vec<(usize, &str)> = findings
            .iter()
            .map(|finding| (finding.line, finding.severity.as_str()))
            .collect();
        assert_eq!(actual, expected, "{} for {path} on:\n{source}", check.check_id);
        assert!(findings.iter().all(|finding| finding.check_id == check.check_id));
    }
}

pub(super) fn python_function(statement_count: usize) -> String {
    let body: String = (0..statement_count - 1)
        .map(|index| format!("    total_{index} = {index}\n\n"))
        .collect();
    format!("def compute():\n{body}")
}

pub(super) fn rust_function(non_blank_lines: usize) -> String {
    let body: String = (0..non_blank_lines - 2)
        .map(|index| format!("    let total_{index} = {index};\n\n"))
        .collect();
    format!("fn compute() {{\n{body}}}\n")
}

pub(super) fn python_match_function() -> String {
    let cases: String = (0..24)
        .map(|index| format!("        case {index}:\n            return {index}\n"))
        .collect();
    format!("def label(value):\n    match value:\n{cases}        case _:\n            return 0\n")
}
