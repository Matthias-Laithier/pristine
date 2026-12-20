mod clauses;
mod lex;
mod named;
mod patterns;
#[cfg(test)]
mod tests;

pub use patterns::{MAX_NAMED_IMPORT_LINES, TEMPLATE_INTERPOLATION};

use std::borrow::Cow;
use std::sync::LazyLock;

use regex::Regex;

use named::{encoded_row_for_line, is_type_only_statement as type_only, line_starts_up_to, parse_named_import};
use patterns::{build_scan_plan, scan_matches};

static RELATIVE_SPECIFIER: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\.\.?(/|$)").ok());

pub fn script_named_at(lines: &[String], line: usize) -> Option<Vec<String>> {
    let start = line.saturating_sub(1);
    let end = (start + MAX_NAMED_IMPORT_LINES).min(lines.len());
    if start >= end {
        return None;
    }
    let first_non_empty = lines[start..end].iter().find(|item| !item.trim_start().is_empty())?;
    let trimmed = first_non_empty.trim_start();
    if !trimmed.starts_with("import") && !trimmed.starts_with("export") {
        return None;
    }
    if let Some(single) = parse_named_import(&lines[start]) {
        return Some(single);
    }
    if end - start == 1 {
        return None;
    }
    parse_named_import(&lines[start..end].join("\n"))
}

pub fn encode_script_named_imports(text: &str, specs: Option<&[(String, usize)]>) -> String {
    let found = specs.map_or_else(|| Cow::Owned(raw_script_specifiers(text)), Cow::Borrowed);
    if found.is_empty() {
        return String::new();
    }
    let max_needed = found
        .iter()
        .map(|(_, line)| line.saturating_sub(1) + MAX_NAMED_IMPORT_LINES)
        .max()
        .unwrap_or(0);
    let starts = line_starts_up_to(text.as_bytes(), max_needed);
    let mut seen = rustc_hash::FxHashSet::default();
    let mut rows = Vec::new();
    for &(_, line) in found.iter() {
        if seen.insert(line)
            && let Some(row) = encoded_row_for_line(text, &starts, line)
        {
            rows.push(row);
        }
    }
    if rows.is_empty() {
        String::new()
    } else {
        format!("\n{}\n", rows.join("\n"))
    }
}

pub fn is_relative_specifier(specifier: &str) -> bool {
    specifier.starts_with("./") || specifier.starts_with("../") || matches!(specifier, "." | "..")
}

pub fn matches_relative_regex(specifier: &str) -> bool {
    RELATIVE_SPECIFIER
        .as_ref()
        .is_some_and(|regex| regex.is_match(specifier))
}

pub fn is_member_access(text: &str, position: usize) -> bool {
    if position == 0 {
        return false;
    }
    let prev = text.as_bytes()[position - 1];
    if prev < 0x80 {
        return prev.is_ascii_alphanumeric() || matches!(prev, b'_' | b'$' | b'.');
    }
    text[..position]
        .chars()
        .next_back()
        .is_some_and(|previous| previous.is_alphanumeric() || matches!(previous, '_' | '$' | '.'))
}

fn scan_specifiers(text: &str, runtime_only: bool, keep: impl Fn(&str) -> bool) -> Vec<(String, usize)> {
    let Some(plan) = build_scan_plan(text) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut line = 1usize;
    let mut previous_start = 0usize;
    let bytes = text.as_bytes();
    scan_matches(text, &plan, |found| {
        if !keep(found.specifier)
            || found.specifier.contains(TEMPLATE_INTERPOLATION)
            || is_member_access(text, found.start)
        {
            return;
        }
        if runtime_only && type_only(&text[found.start..found.end]) {
            return;
        }
        line += memchr::memchr_iter(b'\n', &bytes[previous_start..found.start]).count();
        previous_start = found.start;
        out.push((found.specifier.to_string(), line));
    });
    out
}

pub fn raw_script_specifiers(text: &str) -> Vec<(String, usize)> {
    scan_specifiers(text, false, |_| true)
}

pub fn relative_specifiers(text: &str) -> Vec<(String, usize)> {
    scan_specifiers(text, false, is_relative_specifier)
}

pub fn script_external_imports(text: &str, runtime_only: bool) -> Vec<(String, usize)> {
    scan_specifiers(text, runtime_only, |specifier| !is_relative_specifier(specifier))
}
