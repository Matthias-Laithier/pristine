use crate::reports::findings::{Finding, Severity};
use crate::syntax::{Language, ParsedFile};

pub fn lines(found: &[Finding]) -> Vec<(usize, Severity)> {
    found.iter().map(|finding| (finding.line, finding.severity)).collect()
}

pub fn line_numbers(found: &[Finding]) -> Vec<usize> {
    found.iter().map(|finding| finding.line).collect()
}

pub fn expected(lines: impl IntoIterator<Item = usize>, severity: Severity) -> Vec<(usize, Severity)> {
    lines.into_iter().map(|line| (line, severity)).collect()
}

pub fn assert_lines(found: &[Finding], lines: impl IntoIterator<Item = usize>, severity: Severity) {
    assert_eq!(self::lines(found), expected(lines, severity));
}

pub fn script_language(extension: &str) -> Language {
    match extension {
        "js" => Language::JavaScript,
        "tsx" => Language::Tsx,
        _ => Language::TypeScript,
    }
}

pub fn parse(path: &str, language: Language, source: &str) -> ParsedFile {
    let is_test = crate::files::path_roles::is_test_path(path);
    ParsedFile::parse(path.to_string(), language, source.to_string(), is_test).expect("parse fixture")
}

pub fn run_python(run: fn(&ParsedFile) -> Vec<Finding>, path: &str, source: &str) -> Vec<Finding> {
    run(&parse(path, Language::Python, source))
}

pub fn run_rust(run: fn(&ParsedFile) -> Vec<Finding>, path: &str, source: &str) -> Vec<Finding> {
    run(&parse(path, Language::Rust, source))
}

pub fn run_script(run: fn(&ParsedFile) -> Vec<Finding>, stem: &str, extension: &str, source: &str) -> Vec<Finding> {
    run(&parse(
        &format!("{stem}.{extension}"),
        script_language(extension),
        source,
    ))
}
