use super::FILE_CHECKS;
use crate::reports::findings::Finding;
use crate::syntax::{Language, ParsedFile};
mod code_golf;
mod data;
mod simple;
mod stubs;
pub(super) fn run_at(path: &str, source: &str, language: Language, is_test: bool, check_id: &str) -> Vec<Finding> {
    let parsed = ParsedFile::parse(path.to_string(), language, source.to_string(), is_test).unwrap();
    let check = FILE_CHECKS.iter().find(|check| check.check_id == check_id).unwrap();
    (check.run)(&parsed)
}
pub(super) fn run(path: &str, source: &str, check_id: &str) -> Vec<Finding> {
    run_at(path, source, Language::Python, false, check_id)
}
pub(super) fn lines(findings: &[Finding]) -> Vec<usize> {
    findings.iter().map(|finding| finding.line).collect()
}
