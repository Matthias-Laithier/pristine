mod patterns;

pub use patterns::{MAX_NAMED_IMPORT_LINES, TEMPLATE_INTERPOLATION};

use std::borrow::Cow;
use std::sync::LazyLock;

use regex::{Captures, Regex, RegexBuilder};

use patterns::{TokenPatterns, is_type_only_statement as type_only, tokens};

const SPECIFIER_GROUPS: &[&str] = &["clause", "eclause", "bare", "call", "rcall", "url"];

static NAMED_IMPORT: LazyLock<Option<Regex>> = LazyLock::new(|| {
    RegexBuilder::new(r#"^\s*(?:import|export)\s+(?:type\s+)?\{([^}]+)\}\s+from\s+['"`]"#)
        .dot_matches_new_line(true)
        .build()
        .ok()
});
static NAMED_SPEC: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"^(?:type\s+)?([A-Za-z_$][\w$]*)").ok());
static RELATIVE_SPECIFIER: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\.\.?(/|$)").ok());

fn named_spec(specifier: &str) -> Option<String> {
    NAMED_SPEC
        .as_ref()?
        .captures(specifier.trim())?
        .get(1)
        .map(|name| name.as_str().to_string())
}

pub fn script_named_at(lines: &[String], line: usize) -> Option<Vec<String>> {
    let start = line.saturating_sub(1);
    let end = (start + MAX_NAMED_IMPORT_LINES).min(lines.len());
    if start >= end {
        return None;
    }
    let joined = lines[start..end].join("\n");
    let captures = NAMED_IMPORT.as_ref()?.captures(&joined)?;
    let body = captures.get(1)?.as_str();
    Some(body.split(',').filter_map(named_spec).collect())
}

pub fn encode_script_named_imports(text: &str, specs: Option<&[(String, usize)]>) -> String {
    let found = specs.map_or_else(|| Cow::Owned(raw_script_specifiers(text)), Cow::Borrowed);
    if found.is_empty() {
        return String::new();
    }
    let lines: Vec<String> = text.lines().map(str::to_string).collect();
    let mut seen = rustc_hash::FxHashSet::default();
    let mut rows = Vec::new();
    for (_, line) in found.iter() {
        if !seen.insert(*line) {
            continue;
        }
        if let Some(names) = script_named_at(&lines, *line) {
            rows.push(format!("{line}:{}", names.join(",")));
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
    text[..position]
        .chars()
        .next_back()
        .is_some_and(|previous| previous.is_alphanumeric() || matches!(previous, '_' | '$' | '.'))
}

fn last_export(text: &str) -> Option<usize> {
    text.rfind("from")
        .filter(|from| *from > 0)
        .and_then(|from| text[..from].rfind("export"))
}

fn standard_pattern(tokens: &TokenPatterns, import: bool, require: bool, export: bool) -> &Regex {
    match (import, require, export) {
        (_, true, true) => &tokens.require,
        (_, true, false) => &tokens.import_require,
        (true, false, true) => &tokens.base,
        (false, false, true) => &tokens.export_only,
        _ => &tokens.import_only,
    }
}

fn select_pattern_and_limit(text: &str) -> Option<(&'static Regex, usize)> {
    let last_import = text.rfind("import");
    let last_require = text.rfind("require");
    let last_export = last_export(text);
    if last_import.is_none() && last_require.is_none() && last_export.is_none() {
        return None;
    }
    let mut limit = [last_import, last_require, last_export]
        .into_iter()
        .flatten()
        .max()
        .unwrap_or(0);
    let tokens = tokens()?;
    if last_import.is_some() && text.contains("import.meta.url") {
        limit = limit.max(text.rfind("import.meta.url").unwrap_or(limit));
        let pattern = if last_require.is_some() {
            &tokens.all
        } else {
            &tokens.url
        };
        return Some((pattern, limit));
    }
    let pattern = standard_pattern(
        tokens,
        last_import.is_some(),
        last_require.is_some(),
        last_export.is_some(),
    );
    Some((pattern, limit))
}

fn specifier_value<'a>(captures: &Captures<'a>, name: &str) -> Option<&'a str> {
    ["_sv", "_dv", "_bv"]
        .into_iter()
        .find_map(|suffix| captures.name(&format!("{name}{suffix}")))
        .map(|value| value.as_str())
}

fn matched_specifier<'a>(captures: &Captures<'a>) -> Option<&'a str> {
    SPECIFIER_GROUPS.iter().find_map(|name| specifier_value(captures, name))
}

fn accepted_specifier<'a>(text: &'a str, captures: &Captures<'a>, whole: &str, runtime_only: bool) -> Option<&'a str> {
    let specifier = matched_specifier(captures)?;
    if specifier.contains(TEMPLATE_INTERPOLATION) || is_member_access(text, captures.get(0)?.start()) {
        return None;
    }
    if runtime_only && type_only(whole) {
        return None;
    }
    Some(specifier)
}

fn scan_specifiers(text: &str, runtime_only: bool) -> Vec<(String, usize)> {
    let Some((pattern, limit)) = select_pattern_and_limit(text) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut line = 1usize;
    let mut previous_start = 0usize;
    let bytes = text.as_bytes();
    for captures in pattern.captures_iter(text) {
        let Some(whole) = captures.get(0) else {
            continue;
        };
        let start = whole.start();
        if start > limit {
            break;
        }
        let Some(specifier) = accepted_specifier(text, &captures, whole.as_str(), runtime_only) else {
            continue;
        };
        line += memchr::memchr_iter(b'\n', &bytes[previous_start..start]).count();
        previous_start = start;
        out.push((specifier.to_string(), line));
    }
    out
}

pub fn raw_script_specifiers(text: &str) -> Vec<(String, usize)> {
    scan_specifiers(text, false)
}

pub fn relative_specifiers(text: &str) -> Vec<(String, usize)> {
    scan_specifiers(text, false)
        .into_iter()
        .filter(|(specifier, _)| is_relative_specifier(specifier))
        .collect()
}

pub fn script_external_imports(text: &str, runtime_only: bool) -> Vec<(String, usize)> {
    scan_specifiers(text, runtime_only)
        .into_iter()
        .filter(|(specifier, _)| !is_relative_specifier(specifier))
        .collect()
}
