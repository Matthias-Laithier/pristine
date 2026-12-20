pub(crate) mod script_scopes;

use super::in_tests_module;
use crate::syntax::{ParsedFile, is_in_rust_test_scope};
use tree_sitter::Node;

pub(crate) fn in_rust_test_context(parsed: &ParsedFile, node: Node<'_>) -> bool {
    is_in_rust_test_scope(parsed, node) || in_tests_module(parsed, node)
}

#[cfg(test)]
pub(crate) fn parse(path: &str, language: crate::syntax::Language, source: &str) -> ParsedFile {
    ParsedFile::parse(
        path.to_string(),
        language,
        source.to_string(),
        crate::files::path_roles::is_test_path(std::path::Path::new(path)),
    )
    .expect("parse fixture")
}

#[cfg(test)]
pub(crate) fn lines(findings: &[crate::reports::findings::Finding]) -> Vec<usize> {
    findings.iter().map(|finding| finding.line).collect()
}

#[cfg(test)]
mod tests {
    use crate::checks::registry::{file_checks, path_checks};

    #[test]
    fn exports_expected_metadata() {
        let file_ids: Vec<_> = file_checks().iter().map(|check| check.check_id).collect();
        for expected in ["TEST-1", "TEST-3", "TEST-4", "TEST-5"] {
            assert!(file_ids.contains(&expected), "missing file check {expected}");
        }
        let path_ids: Vec<_> = path_checks().iter().map(|check| check.check_id).collect();
        assert!(path_ids.contains(&"TEST-2"), "missing path check TEST-2");
    }
}
