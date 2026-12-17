//! DEP-7 declarative ownership rules for imports and calls.

use std::borrow::Cow;
use std::sync::LazyLock;

use regex::{Regex, RegexBuilder};
use rustc_hash::FxHashMap;
use tree_sitter::Node;

use super::super::common::dotted_name;
use crate::contract::{OwnershipRule, matches_glob};
use crate::imports::edges::SourceFile;
use crate::imports::python_statements::python_imports;
use crate::imports::script_imports::specifiers::script_external_imports;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::node_text;
use crate::syntax::parsing::subtree_nodes;

pub const CHECK_ID: &str = "DEP-7";
const PYTHON_SUFFIX: &str = ".py";
const FUNCTION_PREFIX_WINDOW: usize = 32;

static WHITESPACE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+").expect("whitespace regex"));
static SCRIPT_STRIP: LazyLock<Regex> = LazyLock::new(|| {
    RegexBuilder::new(r#"//[^\n]*|/\*.*?\*/|'(?:\\.|[^'\\\n])*'|"(?:\\.|[^"\\\n])*"|`(?:\\.|[^`\\])*`"#)
        .dot_matches_new_line(true)
        .build()
        .expect("script strip regex")
});
static SCRIPT_NAMED_IMPORTS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\bimport\s*\{([^}]+)\}").expect("named import regex"));
static SCRIPT_ALIAS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\b([A-Za-z_$][\w$]*)\s+as\s+([A-Za-z_$][\w$]*)").expect("script alias regex"));
static SCRIPT_CALL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"([A-Za-z_$][\w$]*(?:\s*\.\s*[A-Za-z_$][\w$]*)*)\s*\(").expect("script call regex"));
static FUNCTION_DECLARATION_PREFIX: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"function\s*\*?\s*$").expect("function prefix regex"));

pub fn module_matches(imported: &str, forbidden: &str) -> bool {
    imported == forbidden
        || imported.starts_with(&format!("{forbidden}."))
        || imported.starts_with(&format!("{forbidden}/"))
}

pub fn external_imports(source: &SourceFile) -> Vec<(String, usize)> {
    if source.path.ends_with(PYTHON_SUFFIX) {
        python_imports(source.text())
            .into_iter()
            .filter(|statement| statement.level == 0 && !statement.module.is_empty())
            .map(|statement| (statement.module, statement.line))
            .collect()
    } else {
        script_external_imports(source.text(), false)
    }
}

fn is_member_access(text: &str, position: usize) -> bool {
    let Some(prefix) = text.get(..position) else {
        return false;
    };
    prefix
        .chars()
        .next_back()
        .is_some_and(|previous| previous.is_alphanumeric() || matches!(previous, '_' | '$' | '.'))
}

fn preserve_newlines(captures: &regex::Captures<'_>) -> String {
    "\n".repeat(captures[0].matches('\n').count())
}

fn record_import(node: Node<'_>, text: &str, bindings: &mut FxHashMap<String, String>) {
    match node.kind() {
        "import_statement" => {
            for name in field_children(node, "name") {
                if name.kind() == "aliased_import" {
                    let Some(imported) = name.child_by_field_name("name") else {
                        continue;
                    };
                    let Some(alias) = name.child_by_field_name("alias") else {
                        continue;
                    };
                    bindings.insert(
                        node_text(text, alias).to_string(),
                        node_text(text, imported).to_string(),
                    );
                } else {
                    let value = node_text(text, name);
                    let local = value.split('.').next().unwrap_or(value);
                    bindings.insert(local.to_string(), local.to_string());
                }
            }
        }
        "import_from_statement" | "future_import_statement" => {
            let raw_module = if node.kind() == "future_import_statement" {
                Cow::Borrowed("__future__")
            } else {
                node.child_by_field_name("module_name")
                    .map(|module| node_text(text, module))
                    .map(Cow::Borrowed)
                    .unwrap_or(Cow::Borrowed(""))
            };
            let level = raw_module.bytes().take_while(|byte| *byte == b'.').count();
            let module = raw_module.trim_start_matches('.');
            let prefix = if level == 0 && !module.is_empty() {
                format!("{module}.")
            } else {
                String::new()
            };
            if !prefix.is_empty() {
                for name in field_children(node, "name") {
                    let (local, original) = if name.kind() == "aliased_import" {
                        let Some(imported) = name.child_by_field_name("name") else {
                            continue;
                        };
                        let Some(alias) = name.child_by_field_name("alias") else {
                            continue;
                        };
                        (node_text(text, alias), node_text(text, imported))
                    } else {
                        (node_text(text, name), node_text(text, name))
                    };
                    if local == "*" {
                        continue;
                    }
                    bindings.insert(local.to_string(), format!("{prefix}{original}"));
                }
            }
        }
        _ => {}
    }
}

fn field_children<'a>(node: Node<'a>, field: &str) -> Vec<Node<'a>> {
    let mut cursor = node.walk();
    node.children_by_field_name(field, &mut cursor).collect()
}

fn qualify(name: &str, bindings: &FxHashMap<String, String>) -> Option<String> {
    let (head, dot, rest) = match name.find('.') {
        Some(index) => (&name[..index], ".", &name[index + 1..]),
        None => (name, "", ""),
    };
    let base = bindings.get(head)?;
    Some(format!("{base}{dot}{rest}"))
}

fn python_calls(text: &str) -> Vec<(String, String, bool, usize)> {
    let Some(tree) = crate::imports::python_statements::parse_python_ast(text) else {
        return Vec::new();
    };
    let nodes = subtree_nodes(tree.root_node());
    let mut bindings: FxHashMap<String, String> = FxHashMap::default();
    for node in &nodes {
        if matches!(
            node.kind(),
            "import_statement" | "import_from_statement" | "future_import_statement"
        ) {
            record_import(*node, text, &mut bindings);
        }
    }
    let mut found = Vec::new();
    for node in &nodes {
        if node.kind() != "call" {
            continue;
        }
        let Some(function) = node.child_by_field_name("function") else {
            continue;
        };
        let Some(raw) = dotted_name(text, function) else {
            continue;
        };
        let head = raw.split('.').next().unwrap_or(&raw);
        let is_bound = bindings.contains_key(head);
        let resolved = if is_bound {
            qualify(&raw, &bindings).unwrap_or_else(|| raw.clone())
        } else {
            raw.clone()
        };
        found.push((raw, resolved, is_bound, node.start_position().row + 1));
    }
    found.sort_by(|left, right| left.3.cmp(&right.3).then_with(|| left.0.cmp(&right.0)));
    found
}

fn script_aliases(text: &str) -> FxHashMap<String, String> {
    let mut aliases = FxHashMap::default();
    for block in SCRIPT_NAMED_IMPORTS.captures_iter(text) {
        let Some(body) = block.get(1) else {
            continue;
        };
        for pair in SCRIPT_ALIAS.captures_iter(body.as_str()) {
            let (Some(original), Some(alias)) = (pair.get(1), pair.get(2)) else {
                continue;
            };
            aliases.insert(alias.as_str().to_string(), original.as_str().to_string());
        }
    }
    aliases
}

fn script_calls(text: &str) -> Vec<(String, String, bool, usize)> {
    let cleaned = SCRIPT_STRIP.replace_all(text, preserve_newlines);
    let aliases = script_aliases(&cleaned);
    let mut found = Vec::new();
    let mut line = 1usize;
    let mut last_position = 0usize;
    for call in SCRIPT_CALL.captures_iter(&cleaned) {
        let Some(matched) = call.get(0) else {
            continue;
        };
        let start = matched.start();
        if start < last_position {
            continue;
        }
        line += cleaned[last_position..start].matches('\n').count();
        last_position = start;
        if is_member_access(&cleaned, start) {
            continue;
        }
        let window_start = start.saturating_sub(FUNCTION_PREFIX_WINDOW);
        if FUNCTION_DECLARATION_PREFIX.is_match(&cleaned[window_start..start]) {
            continue;
        }
        let Some(name) = call.get(1) else {
            continue;
        };
        let raw = WHITESPACE.replace_all(name.as_str(), "").into_owned();
        let head = raw.split('.').next().unwrap_or(&raw);
        let is_bound = aliases.contains_key(head);
        let resolved = if is_bound {
            qualify(&raw, &aliases).unwrap_or_else(|| raw.clone())
        } else {
            raw.clone()
        };
        found.push((raw, resolved, is_bound, line));
    }
    found
}

fn matches_call(raw: &str, resolved: &str, target: &str, is_bound: bool) -> bool {
    if target == raw || target == resolved {
        return true;
    }
    !target.contains('.') && is_bound && resolved.ends_with(&format!(".{target}"))
}

fn ownership_message(kind: &str, name: &str, rule: &OwnershipRule) -> String {
    let suffix = if rule.reason.is_empty() {
        String::new()
    } else {
        format!("; {}", rule.reason)
    };
    format!(
        "ownership violation: {kind} '{name}' is restricted to {}{suffix}",
        rule.only_in.join(", ")
    )
}

fn import_ownership_findings(source: &SourceFile, rules: &[&OwnershipRule]) -> Vec<Finding> {
    let import_rules: Vec<&OwnershipRule> = rules.iter().copied().filter(|rule| !rule.imports.is_empty()).collect();
    if import_rules.is_empty() {
        return Vec::new();
    }
    let mut findings = Vec::new();
    for (imported, line) in external_imports(source) {
        for rule in &import_rules {
            if rule.imports.iter().any(|pattern| module_matches(&imported, pattern)) {
                findings.push(Finding::code(
                    source.path.clone(),
                    line,
                    CHECK_ID,
                    Severity::Error,
                    ownership_message("import", &imported, rule),
                ));
            }
        }
    }
    findings
}

fn call_ownership_findings(source: &SourceFile, rules: &[&OwnershipRule]) -> Vec<Finding> {
    let call_rules: Vec<&OwnershipRule> = rules.iter().copied().filter(|rule| !rule.calls.is_empty()).collect();
    if call_rules.is_empty() {
        return Vec::new();
    }
    if source.text().is_ascii()
        && !call_rules.iter().any(|rule| {
            rule.calls.iter().any(|target| {
                target
                    .rsplit('.')
                    .next()
                    .is_some_and(|tail| source.text().contains(tail))
            })
        })
    {
        return Vec::new();
    }
    let calls = if source.path.ends_with(PYTHON_SUFFIX) {
        python_calls(source.text())
    } else {
        script_calls(source.text())
    };
    let mut findings = Vec::new();
    for (raw, resolved, is_bound, line) in calls {
        for rule in &call_rules {
            for target in &rule.calls {
                if matches_call(&raw, &resolved, target, is_bound) {
                    findings.push(Finding::code(
                        source.path.clone(),
                        line,
                        CHECK_ID,
                        Severity::Error,
                        ownership_message("call", target, rule),
                    ));
                }
            }
        }
    }
    findings
}

pub fn file_ownership_findings(
    source: &SourceFile,
    rules: &[OwnershipRule],
    rel_paths: &FxHashMap<String, String>,
) -> Vec<Finding> {
    let relative = rel_paths.get(&source.path).map(String::as_str).unwrap_or(&source.path);
    let active: Vec<&OwnershipRule> = rules
        .iter()
        .filter(|rule| !rule.only_in.iter().any(|pattern| matches_glob(relative, pattern)))
        .collect();
    if active.is_empty() {
        return Vec::new();
    }
    let mut findings = import_ownership_findings(source, &active);
    findings.extend(call_ownership_findings(source, &active));
    findings
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn module_matches_exact_roots_and_descendants() {
        assert!(module_matches("requests", "requests"));
        assert!(module_matches("requests.adapters", "requests"));
        assert!(module_matches("requests/adapters", "requests"));
        assert!(!module_matches("requests_extra", "requests"));
    }

    #[test]
    fn python_calls_resolve_import_aliases() {
        let calls =
            python_calls("import sqlite3 as sq\nfrom pkg import connect as c\nCONN = sq.connect('x')\nOTHER = c()\n");
        assert!(calls.iter().any(|(raw, resolved, bound, line)| {
            raw == "sq.connect" && resolved == "sqlite3.connect" && *bound && *line == 3
        }));
        assert!(
            calls.iter().any(|(raw, resolved, bound, line)| {
                raw == "c" && resolved == "pkg.connect" && *bound && *line == 4
            })
        );
    }

    #[test]
    fn script_calls_ignore_comments_strings_and_functions() {
        let calls = script_calls(
            "// fetch('commented')\nconst s = \"fetch('string')\";\nfunction local(url: string) { return url; }\nlocal('a');\n",
        );
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0, "local");
        assert_eq!(calls[0].3, 4);
    }

    #[test]
    fn script_calls_follow_named_import_aliases() {
        let calls = script_calls("import { fetchData as load } from './api';\nload('/a');\n");
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0, "load");
        assert_eq!(calls[0].1, "fetchData");
        assert!(calls[0].2);
    }
}
