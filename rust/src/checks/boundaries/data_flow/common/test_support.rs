use crate::reports::findings::Finding;
use crate::syntax::{Language, ParsedFile};

pub fn parse_with(name: &str, text: &str, language: Language, is_test: bool) -> ParsedFile {
    ParsedFile::parse(name.to_string(), language, text.to_string(), is_test).expect("parse")
}

pub fn parse(name: &str, text: &str) -> ParsedFile {
    parse_with(name, text, Language::Python, false)
}

pub fn parse_language(name: &str, text: &str, language: Language) -> ParsedFile {
    let is_test = crate::files::path_roles::is_test_path(name);
    parse_with(name, text, language, is_test)
}

pub fn parse_test(name: &str, text: &str) -> ParsedFile {
    parse_with(name, text, Language::Python, true)
}

pub fn parse_ts(name: &str, text: &str) -> ParsedFile {
    parse_with(name, text, Language::TypeScript, false)
}

pub fn parse_script(name: &str, text: &str) -> ParsedFile {
    let language = if name.ends_with(".tsx") {
        Language::Tsx
    } else if name.ends_with(".js") || name.ends_with(".jsx") {
        Language::JavaScript
    } else {
        Language::TypeScript
    };
    parse_with(name, text, language, false)
}

pub fn parse_rust(name: &str, text: &str) -> ParsedFile {
    let is_test = crate::files::path_roles::is_test_path(name);
    parse_with(name, text, Language::Rust, is_test)
}

pub fn finding_lines(parsed: &ParsedFile, check: fn(&ParsedFile) -> Vec<Finding>) -> Vec<usize> {
    check(parsed).into_iter().map(|finding| finding.line).collect()
}
