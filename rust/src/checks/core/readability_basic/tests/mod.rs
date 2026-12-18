use crate::checks::definitions::FileCheck;
use crate::reports::findings::Finding;
use crate::syntax::{Language, ParsedFile};
mod comments;
mod dispatch;
mod size_limits;
mod structure;
pub(super) type Expected = &'static [(usize, &'static str)];
pub(super) type Case = (&'static str, Language, &'static str, Expected);
pub(super) fn parse(path: &str, language: Language, source: &str) -> ParsedFile {
    let is_test = crate::files::path_roles::is_test_path(std::path::Path::new(path));
    ParsedFile::parse(path.to_string(), language, source.to_string(), is_test).expect("source parses")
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
        assert_findings(&findings, check.check_id, expected);
    }
}
