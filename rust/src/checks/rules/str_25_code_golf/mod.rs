mod language;
mod python;
mod python_checks;
mod script;
mod ternary;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;

use crate::checks::definitions::{CheckLanguages, FileCheck, FileVisitor, FindingScope, NodeVisitor, VisitorFileCheck};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{Language, ParsedFile};
use ternary::check_nested_ternary;

pub const CHECK: VisitorFileCheck = VisitorFileCheck {
    check: FileCheck {
        check_id: "STR-25",
        anchor: FindingScope::Line,
        title: "Code Golf and Artificial Compression",
        summary: concat!(
            "Python and Rust lines over 300 characters (outside Rust multiline/raw strings and #[cfg(test)]) or over 20 ",
            "elements of one collection literal (Python literals, Rust arrays/vec![]) per line. Multiple statements packed ",
            "onto one line with ';', inline Python bodies, sole ellipsis function bodies (allowed in .pyi), deeply nested ",
            "ternaries (depth >= 3 or nested in true/consequent branch), Python private helpers taking 10+ parameters, and ",
            "synchronous inline IIFEs inside JS/TS function bodies."
        ),
        languages: CheckLanguages::All,
        run: check_code_golf,
    },
    visitor: NodeVisitor::Stateful {
        kinds: visitor_kinds,
        start: start_visitor,
    },
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::production(
    "src/golf.rs",
    "const ITEMS: [u8; 21] = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21];\n",
));

const MAX_LENGTH: usize = 300;
const MAX_ELEMENTS: usize = 20;
const CHAIN_DEPTH: usize = 4;
const BRANCH_DEPTH: usize = 3;
const SEMICOLON_MSG: &str = "multiple statements packed onto one line with ';'; put each statement on its own line and refactor cleanly instead of compressing code to stay under line limits";
const TERNARY_MSG: &str = "nested ternary expression; replace with an explicit if/elif/else or lookup table instead of flattening control flow into code golf";

type Errors = BTreeMap<usize, String>;

fn visitor_kinds(language: Language) -> &'static [&'static str] {
    match language {
        Language::Python => python::PYTHON_KINDS,
        lang if lang.is_script() => script::SCRIPT_KINDS,
        Language::Rust => language::RUST_KINDS,
        _ => &[],
    }
}

fn start_visitor<'a>(parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    match parsed.language {
        Language::Python => python::start_python(parsed),
        lang if lang.is_script() => script::start_script(parsed),
        Language::Rust => language::start_rust(parsed),
        _ => None,
    }
}

fn check_code_golf(parsed: &ParsedFile) -> Vec<Finding> {
    CHECK.visitor.run(parsed)
}

fn line_finding(parsed: &ParsedFile, line: usize, severity: Severity, message: impl Into<String>) -> Finding {
    Finding::code(parsed.path.clone(), line, "STR-25", severity, message)
}

fn check_chunk(chunk: &[u8], long_line: &mut bool, dense: &mut bool) {
    let len = chunk.len().saturating_sub(usize::from(chunk.ends_with(b"\r")));
    *long_line |= len > MAX_LENGTH;
    if !*dense && len >= MAX_ELEMENTS {
        *dense = memchr::memchr_iter(b',', chunk).count() >= MAX_ELEMENTS;
    }
}

fn scan_line_flags(text: &str) -> (bool, bool) {
    let bytes = text.as_bytes();
    let mut start = 0;
    let mut long_line = false;
    let mut dense = false;
    for end in memchr::memchr_iter(b'\n', bytes) {
        check_chunk(&bytes[start..end], &mut long_line, &mut dense);
        if long_line && dense {
            return (true, true);
        }
        start = end + 1;
    }
    if start < bytes.len() {
        check_chunk(&bytes[start..], &mut long_line, &mut dense);
    }
    (long_line, dense)
}

fn for_each_line(text: &str, mut visit: impl FnMut(usize, usize, &str)) {
    let mut start = 0;
    let mut line = 1;
    let mut characters = text.char_indices();
    while let Some((index, character)) = characters.next() {
        if !matches!(
            character,
            '\n' | '\r' | '\x0b' | '\x0c' | '\x1c'..='\x1e' | '\u{85}' | '\u{2028}' | '\u{2029}'
        ) {
            continue;
        }
        visit(line, start, &text[start..index]);
        line += 1;
        start = index + character.len_utf8();
        if character == '\r' && text[start..].starts_with('\n') {
            characters.next();
            start += 1;
        }
    }
    if start < text.len() {
        visit(line, start, &text[start..]);
    }
}

fn long_line_length(text: &str) -> Option<usize> {
    if text.len() <= MAX_LENGTH {
        return None;
    }
    let length = text.chars().count();
    (length > MAX_LENGTH).then_some(length)
}

fn record_element_count(errors: &mut Errors, line: usize, count: usize) {
    if count > MAX_ELEMENTS {
        errors.entry(line).or_insert_with(|| {
            format!("{count} collection elements on one line (limit {MAX_ELEMENTS}); split the data")
        });
    }
}

fn ordered_findings(parsed: &ParsedFile, errors: Errors) -> Vec<Finding> {
    errors
        .into_iter()
        .map(|(line, message)| line_finding(parsed, line, Severity::Error, message))
        .collect()
}
