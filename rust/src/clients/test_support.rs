use crate::syntax::{Language, ParsedFile};

pub fn parse(name: &str, language: Language, text: &str) -> ParsedFile {
    ParsedFile::parse(name.to_string(), language, text.to_string(), false).expect("parse")
}

pub fn python(name: &str, text: &str) -> ParsedFile {
    parse(name, Language::Python, text)
}

pub fn typescript(name: &str, text: &str) -> ParsedFile {
    parse(name, Language::TypeScript, text)
}
