use std::sync::LazyLock;

use regex::{Captures, Regex};
use rustc_hash::FxHashMap;

#[path = "rules.rs"]
mod rules;
static ASSIGNMENT: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"^(?:(?:export|override|private)\s+)*([\w.\-/]+)\s*(:{1,3}=|\?=|\+=|!=|=)\s*(.*)$").ok()
});
static INCLUDE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"^-?s?include\s+(.+)$").ok());
static DEFINE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^(?:(?:export|override|private)\s+)*define\b").ok());
const CONDITIONAL_DIRECTIVES: &[&str] = &["ifeq", "ifneq", "ifdef", "ifndef", "else", "endif"];
const RECIPE_FLAGS: &[char] = &['@', '-', '+', ' ', '\t'];
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    pub path: String,
    pub line: usize,
    pub prerequisites: Vec<String>,
    pub recipe: Vec<String>,
    pub ignored_error_commands: Vec<String>,
}
#[derive(Debug, Default)]
pub struct MakefileSyntax {
    pub path: String,
    pub rules: FxHashMap<String, Rule>,
    pub order: Vec<String>,
    pub variables: FxHashMap<String, String>,
    pub includes: Vec<String>,
    pub special_targets: Vec<String>,
    current_rules: Vec<String>,
    inside_define: bool,
}
impl MakefileSyntax {
    pub fn new(path: &str) -> Self {
        Self {
            path: path.to_string(),
            ..Self::default()
        }
    }
}
pub fn is_plain_target(name: &str) -> bool {
    !name.starts_with('.') && !name.contains('$') && !name.contains('%')
}
pub fn logical_lines(text: &str) -> Vec<(usize, String)> {
    if !text.contains('\\') {
        return text
            .lines()
            .enumerate()
            .map(|(index, line)| (index + 1, line.to_string()))
            .collect();
    }
    let mut joined = Vec::new();
    let mut start = 0usize;
    let mut parts: Vec<String> = Vec::new();
    for (index, raw) in text.lines().enumerate() {
        let number = index + 1;
        if start == 0 {
            start = number;
        }
        parts.push(raw.strip_suffix('\\').unwrap_or(raw).to_string());
        if !raw.ends_with('\\') {
            joined.push((start, parts.join(" ")));
            start = 0;
            parts.clear();
        }
    }
    if !parts.is_empty() {
        joined.push((start, parts.join(" ")));
    }
    joined
}
fn parse_rule(statement: &str) -> Option<(Vec<String>, String)> {
    let colon = statement.find(':')?;
    let name_part = &statement[..colon];
    if name_part.contains('=') || name_part.trim().is_empty() {
        return None;
    }
    let mut rest = &statement[colon + 1..];
    if let Some(stripped) = rest.strip_prefix(':') {
        rest = stripped;
    }
    if rest.starts_with('=') {
        return None;
    }
    let names: Vec<String> = name_part.split_whitespace().map(str::to_string).collect();
    if names.is_empty() {
        return None;
    }
    Some((names, rest.trim_start().to_string()))
}
pub fn parse_makefile(text: &str, path: &str) -> MakefileSyntax {
    let mut syntax = MakefileSyntax::new(path);
    for (line_number, line) in logical_lines(text) {
        syntax.read(line_number, &line);
    }
    syntax
}
fn is_directive(statement: &str) -> bool {
    if statement.is_empty() {
        return true;
    }
    statement
        .split_whitespace()
        .next()
        .is_some_and(|word| CONDITIONAL_DIRECTIVES.contains(&word))
}
fn matches(pattern: &LazyLock<Option<Regex>>, text: &str) -> bool {
    captures(pattern, text).is_some()
}
fn captures<'a>(pattern: &LazyLock<Option<Regex>>, text: &'a str) -> Option<Captures<'a>> {
    LazyLock::force(pattern).as_ref()?.captures(text)
}
