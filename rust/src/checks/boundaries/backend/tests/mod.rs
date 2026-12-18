mod caches_tests;
mod fastapi_tests;
mod handlers_tests;
mod loops_tests;
mod pydantic_tests;
mod resources_tests;
mod rust_caches_tests;
mod rust_tests;
mod sqlalchemy_tests;

use crate::reports::findings::Finding;
use crate::syntax::{Language, ParsedFile};

pub use crate::reports::findings::Severity;

pub type Check = fn(&ParsedFile) -> Vec<Finding>;

pub fn parse(path: &str, source: &str, language: Language) -> ParsedFile {
    ParsedFile::parse(
        path.to_string(),
        language,
        source.to_string(),
        crate::files::is_test_path(path),
    )
    .expect("source should parse")
}

pub fn run_at(check: Check, path: &str, source: &str, language: Language) -> Vec<Finding> {
    check(&parse(path, source, language))
}
pub fn py(check: Check, source: &str) -> Vec<Finding> {
    run_at(check, "app/api.py", source, Language::Python)
}
pub fn py_at(check: Check, path: &str, source: &str) -> Vec<Finding> {
    run_at(check, path, source, Language::Python)
}
pub fn ts(check: Check, source: &str) -> Vec<Finding> {
    run_at(check, "src/service.ts", source, Language::TypeScript)
}
pub fn lines(findings: &[Finding]) -> Vec<usize> {
    findings.iter().map(|finding| finding.line).collect()
}
pub fn lines_and_severities(findings: &[Finding]) -> Vec<(usize, Severity)> {
    findings
        .iter()
        .map(|finding| (finding.line, finding.severity))
        .collect()
}
