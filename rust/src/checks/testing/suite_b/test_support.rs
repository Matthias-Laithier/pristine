use crate::files::path_roles::is_test_path;
use crate::reports::findings::Finding;
use crate::syntax::{Language, ParsedFile};

pub(super) fn parse(path: &str, source: &str, language: Language) -> ParsedFile {
    ParsedFile::parse(path.to_string(), language, source.to_string(), is_test_path(path)).expect("test source parses")
}

pub(super) fn lines(findings: &[Finding]) -> Vec<(usize, &'static str)> {
    findings
        .iter()
        .map(|finding| (finding.line, finding.severity.as_str()))
        .collect()
}
