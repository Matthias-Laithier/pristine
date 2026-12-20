use std::path::Path;

use crate::files::path_roles::is_test_path;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{Language, ParsedFile};

pub(crate) fn parsed(path: &str, text: &str) -> ParsedFile {
    let language = Language::from_path(Path::new(path)).expect("known source language");
    ParsedFile::parse(
        path.to_string(),
        language,
        text.to_string(),
        is_test_path(Path::new(path)),
    )
    .expect("source parses")
}

fn lines(check: fn(&ParsedFile) -> Vec<Finding>, path: &str, text: &str) -> Vec<(usize, Severity)> {
    check(&parsed(path, text))
        .into_iter()
        .map(|finding| (finding.line, finding.severity))
        .collect()
}

fn sorted_lines(check: fn(&ParsedFile) -> Vec<Finding>, path: &str, text: &str) -> Vec<(usize, Severity)> {
    let mut found = lines(check, path, text);
    found.sort();
    found
}

fn at(lines: &[usize], severity: Severity) -> Vec<(usize, Severity)> {
    lines.iter().map(|line| (*line, severity)).collect()
}

pub(crate) fn expect(
    check: fn(&ParsedFile) -> Vec<Finding>,
    path: &str,
    text: &str,
    expected: &[usize],
    severity: Severity,
    context: &str,
) {
    assert_eq!(lines(check, path, text), at(expected, severity), "{context}");
}

pub(crate) fn expect_sorted_pairs(
    check: fn(&ParsedFile) -> Vec<Finding>,
    path: &str,
    text: &str,
    expected: &[(usize, Severity)],
    context: &str,
) {
    assert_eq!(sorted_lines(check, path, text), expected, "{context}");
}
