use std::collections::BTreeSet;
use std::sync::LazyLock;

use regex::{Regex, RegexBuilder};

use crate::imports::paths::{join, normpath};

const BUILD_PREFIXES: &[&str] = &["dist/", "build/"];
const EXTERNAL_PREFIXES: &[&str] = &["http://", "https://", "//", "data:"];
const MAX_JSON_DEPTH: usize = 64;
const MAX_JSON_ITEMS: usize = 4096;

static HTML_SCRIPT_SRC: LazyLock<Option<Regex>> = LazyLock::new(|| {
    RegexBuilder::new(r#"<script\b[^>]*\bsrc\s*=\s*["']([^"']+)["']"#)
        .case_insensitive(true)
        .build()
        .ok()
});

fn script_tables<'a>(project: Option<&'a toml::Table>, poetry: Option<&'a toml::Table>) -> Vec<&'a toml::Table> {
    let mut tables = Vec::new();
    for (owner, key) in [(project, "scripts"), (project, "gui-scripts"), (poetry, "scripts")] {
        tables.extend(owner.and_then(|owner| owner.get(key)).and_then(toml::Value::as_table));
    }
    tables.extend(
        project
            .and_then(|project| project.get("entry-points"))
            .and_then(toml::Value::as_table)
            .into_iter()
            .flat_map(|table| table.values())
            .filter_map(toml::Value::as_table),
    );
    tables
}

fn table_targets(table: &toml::Table) -> impl Iterator<Item = String> + '_ {
    table
        .values()
        .filter_map(toml::Value::as_str)
        .filter(|target| !target.trim().is_empty())
        .map(|target| target.split(':').next().unwrap_or("").trim().to_string())
}

pub(super) fn parse_pyproject(text: &str) -> Vec<String> {
    if !text.contains("scripts") && !text.contains("entry-points") {
        return Vec::new();
    }
    let Ok(document) = text.parse::<toml::Value>() else {
        return Vec::new();
    };
    let project = document.get("project").and_then(toml::Value::as_table);
    let poetry = document
        .get("tool")
        .and_then(toml::Value::as_table)
        .and_then(|tool| tool.get("poetry"))
        .and_then(toml::Value::as_table);
    script_tables(project, poetry)
        .into_iter()
        .flat_map(table_targets)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

fn push_json_children<'a>(
    current: &'a serde_json::Value,
    depth: usize,
    stack: &mut Vec<(&'a serde_json::Value, usize)>,
) {
    if depth >= MAX_JSON_DEPTH {
        return;
    }
    let child_depth = depth + 1;
    match current {
        serde_json::Value::Array(items) => stack.extend(items.iter().rev().map(|item| (item, child_depth))),
        serde_json::Value::Object(items) => stack.extend(items.values().rev().map(|item| (item, child_depth))),
        _ => {}
    }
}

fn collect_strings(value: &serde_json::Value) -> Vec<String> {
    let mut result = Vec::new();
    let mut stack = vec![(value, 0usize)];
    for _ in 0..MAX_JSON_ITEMS {
        let Some((current, depth)) = stack.pop() else {
            break;
        };
        if let Some(text) = current.as_str() {
            result.push(text.to_string());
            continue;
        }
        push_json_children(current, depth, &mut stack);
    }
    result
}

pub(super) fn parse_script_manifest(text: &str, name: &str) -> Vec<String> {
    if name == "package.json" {
        let Ok(package) = serde_json::from_str::<serde_json::Value>(text) else {
            return Vec::new();
        };
        let Some(package) = package.as_object() else {
            return Vec::new();
        };
        return ["main", "module", "bin", "exports"]
            .iter()
            .filter_map(|key| package.get(*key))
            .flat_map(collect_strings)
            .collect();
    }
    if !text.to_lowercase().contains("<script") {
        return Vec::new();
    }
    HTML_SCRIPT_SRC.as_ref().map_or_else(Vec::new, |pattern| {
        pattern
            .captures_iter(text)
            .filter_map(|captures| captures.get(1))
            .map(|value| value.as_str().trim().to_string())
            .collect()
    })
}

fn cleaned_target(target: &str) -> Option<String> {
    if target.is_empty() || EXTERNAL_PREFIXES.iter().any(|prefix| target.starts_with(prefix)) {
        return None;
    }
    let cleaned = target.split(['?', '#']).next().unwrap_or("");
    Some(normpath(cleaned.trim_start_matches('/')))
}

fn target_variants(cleaned: String) -> Vec<String> {
    std::iter::once(cleaned.clone())
        .chain(
            BUILD_PREFIXES
                .iter()
                .filter_map(|prefix| cleaned.strip_prefix(prefix).map(|stripped| format!("src/{stripped}"))),
        )
        .collect()
}

pub(super) fn expand_script_targets(raw_targets: &[String], relative_dir: &str) -> Vec<String> {
    raw_targets
        .iter()
        .filter_map(|target| cleaned_target(target))
        .flat_map(target_variants)
        .map(|variant| normpath(&join(relative_dir, &variant)))
        .collect()
}
