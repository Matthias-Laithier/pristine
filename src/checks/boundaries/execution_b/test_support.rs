use crate::files::is_test_path;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::ParsedFile;

pub use crate::reports::findings::Severity::{Error as E, Warning as W};
pub use crate::syntax::Language::{self, Python, Tsx, TypeScript};

macro_rules! case {
    ($check:expr, $path:expr, $language:expr, $source:expr, $expected:expr, $messages:expr) => {{
        let findings = $crate::checks::boundaries::execution_b::test_support::run($check, $path, $source, $language);
        assert_eq!(
            $crate::checks::boundaries::execution_b::test_support::line_severity(&findings),
            $expected
        );
        $crate::checks::boundaries::execution_b::test_support::assert_messages(&findings, &$messages);
    }};
}

pub(crate) use case;

pub fn assert_messages(findings: &[Finding], needles: &[(usize, &str)]) {
    for &(index, needle) in needles {
        let message = &findings[index].message;
        assert!(message.contains(needle), "{message} lacks {needle}");
    }
}

pub fn parse(path: &str, language: Language, source: &str) -> ParsedFile {
    ParsedFile::parse(path.to_string(), language, source.to_string(), is_test_path(path)).expect("source should parse")
}

pub fn run(check: fn(&ParsedFile) -> Vec<Finding>, path: &str, source: &str, language: Language) -> Vec<Finding> {
    check(&parse(path, language, source))
}

pub fn line_severity(findings: &[Finding]) -> Vec<(usize, Severity)> {
    findings
        .iter()
        .map(|finding| (finding.line, finding.severity))
        .collect()
}
