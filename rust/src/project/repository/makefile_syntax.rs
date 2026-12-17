//! Line-oriented GNU Makefile syntax extraction.

use std::sync::LazyLock;

use regex::Regex;
use rustc_hash::FxHashMap;

static ASSIGNMENT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:(?:export|override|private)\s+)*([\w.\-/]+)\s*(:{1,3}=|\?=|\+=|!=|=)\s*(.*)$")
        .expect("valid regex")
});
static RULE_BODY_ASSIGNMENT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:(?:export|override|private)\s+)*([\w.\-/]+)\s*(:{1,3}=|\?=|\+=|!=|=)\s*(.*)$")
        .expect("valid regex")
});
static INCLUDE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^-?s?include\s+(.+)$").expect("valid regex"));
static DEFINE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(?:(?:export|override|private)\s+)*define\b").expect("valid regex"));

const RECIPE_FLAGS: &[char] = &['@', '-', '+', ' ', '\t'];
const CONDITIONAL_DIRECTIVES: &[&str] = &["ifeq", "ifneq", "ifdef", "ifndef", "else", "endif"];

/// One Makefile rule, merged across repeated definitions and includes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    pub path: String,
    pub line: usize,
    pub prerequisites: Vec<String>,
    pub recipe: Vec<String>,
    pub ignored_error_commands: Vec<String>,
}

/// Extracted syntax of one parsed Makefile.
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

    fn read(&mut self, line_number: usize, line: &str) {
        if self.inside_define {
            self.inside_define = line.trim() != "endef";
            return;
        }
        if line.starts_with('\t') {
            self.add_recipe_line(line);
            return;
        }
        let statement = line.split('#').next().unwrap_or("").trim();
        if statement.is_empty()
            || statement
                .split_whitespace()
                .next()
                .is_some_and(|word| CONDITIONAL_DIRECTIVES.contains(&word))
        {
            return;
        }
        self.current_rules.clear();
        self.read_statement(line_number, statement);
    }

    fn read_statement(&mut self, line_number: usize, statement: &str) {
        if DEFINE.is_match(statement) {
            self.inside_define = true;
            return;
        }
        if let Some(captures) = INCLUDE.captures(statement) {
            self.includes.extend(captures[1].split_whitespace().map(str::to_string));
            return;
        }
        if let Some(captures) = ASSIGNMENT.captures(statement) {
            let name = captures[1].to_string();
            let operator = captures[2].to_string();
            let value = captures[3].to_string();
            self.assign(&name, &operator, &value);
            return;
        }
        if let Some((names, body)) = parse_rule(statement) {
            self.add_rule(line_number, &names, &body);
        }
    }

    fn assign(&mut self, name: &str, operator: &str, value: &str) {
        let stripped = value.trim();
        let current = self.variables.get(name).cloned();
        if operator == "+=" {
            self.variables.insert(
                name.to_string(),
                match current {
                    None => stripped.to_string(),
                    Some(current) if current.is_empty() => stripped.to_string(),
                    Some(current) => format!("{current} {stripped}").trim().to_string(),
                },
            );
        } else if operator != "?=" || !self.variables.contains_key(name) {
            self.variables.insert(name.to_string(), stripped.to_string());
        }
    }

    fn add_rule(&mut self, line_number: usize, names: &[String], body: &str) {
        if RULE_BODY_ASSIGNMENT.is_match(body) {
            return;
        }
        let (prerequisites, inline_recipe) = match body.split_once(';') {
            Some((prerequisites, recipe)) => (prerequisites, Some(recipe)),
            None => (body, None),
        };
        let normal_prerequisites: Vec<String> = prerequisites
            .split('|')
            .next()
            .unwrap_or("")
            .split_whitespace()
            .map(str::to_string)
            .collect();
        for name in names.iter().filter(|name| name.starts_with('.')) {
            if !self.special_targets.contains(name) {
                self.special_targets.push(name.clone());
            }
        }
        for name in names.iter().filter(|name| is_plain_target(name)) {
            if !self.rules.contains_key(name) {
                self.rules.insert(
                    name.clone(),
                    Rule {
                        path: self.path.clone(),
                        line: line_number,
                        prerequisites: Vec::new(),
                        recipe: Vec::new(),
                        ignored_error_commands: Vec::new(),
                    },
                );
                self.order.push(name.clone());
            }
            if let Some(rule) = self.rules.get_mut(name) {
                rule.prerequisites.extend(normal_prerequisites.iter().cloned());
            }
            self.current_rules.push(name.clone());
        }
        if inline_recipe.is_some_and(|recipe| !recipe.trim().is_empty()) {
            self.add_recipe_line(inline_recipe.unwrap_or(""));
        }
    }

    fn add_recipe_line(&mut self, line: &str) {
        let command = line.trim_start_matches(RECIPE_FLAGS);
        let prefix_len = line.len() - command.len();
        let ignores_errors = line[..prefix_len].contains('-');
        for name in &self.current_rules {
            if let Some(rule) = self.rules.get_mut(name) {
                rule.recipe.push(command.to_string());
                if ignores_errors {
                    rule.ignored_error_commands.push(command.to_string());
                }
            }
        }
    }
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

/// Plain targets are concrete: no dot-prefixed special target, no pattern marker.
pub fn is_plain_target(name: &str) -> bool {
    !name.starts_with('.') && !name.contains('$') && !name.contains('%')
}

/// Split a Makefile into logical lines, joining backslash continuations.
pub fn logical_lines(text: &str) -> Vec<(usize, String)> {
    if !text.contains('\\') {
        return text
            .lines()
            .enumerate()
            .map(|(index, line)| (index + 1, line.to_string()))
            .collect();
    }
    let mut joined: Vec<(usize, String)> = Vec::new();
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

/// Parse Makefile text into rules, variables and includes.
pub fn parse_makefile(text: &str, path: &str) -> MakefileSyntax {
    let mut syntax = MakefileSyntax::new(path);
    for (line_number, line) in logical_lines(text) {
        syntax.read(line_number, &line);
    }
    syntax
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rule_lines_are_parsed_not_recipes_or_assignments() {
        let makefile = "APP := app\n.PHONY: dev check\n dev check: install ## both\n\tcheck-all: not a rule\ncheck-all ?= assignment\ndefine SNIPPET\ncheck-all:\nendef\n";
        let syntax = parse_makefile(makefile, "Makefile");
        assert!(syntax.rules.contains_key("dev"));
        assert!(syntax.rules.contains_key("check"));
        assert!(!syntax.rules.contains_key("check-all"));
        assert!(syntax.special_targets.contains(&".PHONY".to_string()));
        assert_eq!(syntax.variables.get("APP").map(String::as_str), Some("app"));
    }

    #[test]
    fn inline_recipe_and_error_prefixes_are_tracked() {
        let syntax = parse_makefile(
            "check: a | order\n\t-@ruff check . ; echo done\nall: check\n",
            "Makefile",
        );
        let check = syntax.rules.get("check").expect("check rule");
        assert_eq!(check.prerequisites, vec!["a".to_string()]);
        assert_eq!(check.recipe, vec!["ruff check . ; echo done".to_string()]);
        assert_eq!(
            check.ignored_error_commands,
            vec!["ruff check . ; echo done".to_string()]
        );
    }

    #[test]
    fn continuations_join_logical_lines() {
        let lines = logical_lines("check: a \\\n b\n\tcmd \\\n x\n");
        assert_eq!(lines[0], (1, "check: a   b".to_string()));
        assert_eq!(lines[1], (3, "\tcmd   x".to_string()));
    }
}
