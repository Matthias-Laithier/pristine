use super::ownership_imports::{active_rules, import_ownership_findings, python_calls};
use super::shared::{
    CHECK_ID, FUNCTION_PREFIX_WINDOW, PYTHON_SUFFIX, RelPaths, SCRIPT_NOISE, ownership_message, preserve_newlines,
    resolve_call,
};
use crate::contract::OwnershipRule;
use crate::imports::edges::SourceFile;
use crate::imports::script_imports::specifiers::is_member_access;
use crate::reports::findings::{Finding, Severity};
use regex::{Captures, Regex};
use rustc_hash::FxHashMap;
use std::sync::LazyLock;
pub static WHITESPACE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\s+").ok());
pub static SCRIPT_NAMED_IMPORTS: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\bimport\s*\{([^}]+)\}").ok());
pub static SCRIPT_ALIAS: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"\b([A-Za-z_$][\w$]*)\s+as\s+([A-Za-z_$][\w$]*)").ok());
pub static SCRIPT_CALL: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"([A-Za-z_$][\w$]*(?:\s*\.\s*[A-Za-z_$][\w$]*)*)\s*\(").ok());
pub static FUNCTION_DECLARATION_PREFIX: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"function\s*\*?\s*$").ok());
fn script_aliases(text: &str) -> FxHashMap<String, String> {
    let mut aliases = FxHashMap::default();
    let (Some(named), Some(alias)) = (SCRIPT_NAMED_IMPORTS.as_ref(), SCRIPT_ALIAS.as_ref()) else {
        return aliases;
    };
    for block in named.captures_iter(text) {
        let Some(body) = block.get(1) else {
            continue;
        };
        for pair in alias.captures_iter(body.as_str()) {
            let (Some(original), Some(alias)) = (pair.get(1), pair.get(2)) else {
                continue;
            };
            aliases.insert(alias.as_str().to_string(), original.as_str().to_string());
        }
    }
    aliases
}
fn strip_whitespace(text: &str) -> Option<String> {
    WHITESPACE
        .as_ref()
        .map(|pattern| pattern.replace_all(text, "").into_owned())
}
struct CallScanner<'a> {
    cleaned: &'a str,
    line: usize,
    last_position: usize,
}
impl CallScanner<'_> {
    fn advance(&mut self, start: usize) {
        self.line += self.cleaned[self.last_position..start].matches('\n').count();
        self.last_position = start;
    }
    fn inside_function_declaration(&self, start: usize) -> bool {
        let window_start = start.saturating_sub(FUNCTION_PREFIX_WINDOW);
        FUNCTION_DECLARATION_PREFIX
            .as_ref()
            .is_some_and(|pattern| pattern.is_match(&self.cleaned[window_start..start]))
    }
    fn entry(
        &mut self,
        call: &Captures<'_>,
        aliases: &FxHashMap<String, String>,
    ) -> Option<(String, String, bool, usize)> {
        let start = call.get(0)?.start();
        if start < self.last_position {
            return None;
        }
        self.advance(start);
        if is_member_access(self.cleaned, start) || self.inside_function_declaration(start) {
            return None;
        }
        let raw = strip_whitespace(call.get(1)?.as_str())?;
        Some(resolve_call(&raw, aliases, self.line))
    }
}
pub fn script_calls(text: &str) -> Vec<(String, String, bool, usize)> {
    let (Some(strip), Some(pattern)) = (SCRIPT_NOISE.as_ref(), SCRIPT_CALL.as_ref()) else {
        return Vec::new();
    };
    let cleaned = strip.replace_all(text, preserve_newlines);
    let aliases = script_aliases(&cleaned);
    let mut scanner = CallScanner {
        cleaned: &cleaned,
        line: 1,
        last_position: 0,
    };
    let mut found = Vec::new();
    for call in pattern.captures_iter(&cleaned) {
        if let Some(entry) = scanner.entry(&call, &aliases) {
            found.push(entry);
        }
    }
    found
}
fn matches_call(raw: &str, resolved: &str, target: &str, is_bound: bool) -> bool {
    if target == raw || target == resolved {
        return true;
    }
    !target.contains('.') && is_bound && resolved.ends_with(&format!(".{target}"))
}
fn target_tail_in(target: &str, text: &str) -> bool {
    target.rsplit('.').next().is_some_and(|tail| text.contains(tail))
}
fn mentions_any_target(source: &SourceFile, rules: &[&OwnershipRule]) -> bool {
    if !source.text().is_ascii() {
        return true;
    }
    rules
        .iter()
        .any(|rule| rule.calls.iter().any(|target| target_tail_in(target, source.text())))
}
fn call_findings_at(path: &str, call: &(String, String, bool, usize), rules: &[&OwnershipRule]) -> Vec<Finding> {
    let (raw, resolved, is_bound, line) = call;
    rules
        .iter()
        .flat_map(|rule| rule.calls.iter().map(move |target| (rule, target)))
        .filter(|(_, target)| matches_call(raw, resolved, target, *is_bound))
        .map(|(rule, target)| {
            Finding::code(
                path,
                *line,
                CHECK_ID,
                Severity::Error,
                ownership_message("call", target, rule),
            )
        })
        .collect()
}
pub fn call_ownership_findings(source: &SourceFile, rules: &[&OwnershipRule]) -> Vec<Finding> {
    let call_rules: Vec<&OwnershipRule> = rules.iter().copied().filter(|rule| !rule.calls.is_empty()).collect();
    if call_rules.is_empty() || !mentions_any_target(source, &call_rules) {
        return Vec::new();
    }
    let calls = if source.path.ends_with(PYTHON_SUFFIX) {
        python_calls(source.text())
    } else {
        script_calls(source.text())
    };
    calls
        .into_iter()
        .flat_map(|call| call_findings_at(&source.path, &call, &call_rules))
        .collect()
}
pub fn file_ownership_findings(source: &SourceFile, rules: &[OwnershipRule], rel_paths: &RelPaths) -> Vec<Finding> {
    let relative = rel_paths.get(&source.path).map(String::as_str).unwrap_or(&source.path);
    let active = active_rules(rules, relative);
    if active.is_empty() {
        return Vec::new();
    }
    let mut findings = import_ownership_findings(source, &active);
    findings.extend(call_ownership_findings(source, &active));
    findings
}
