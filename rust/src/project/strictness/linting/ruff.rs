//! Ruff rule-set configuration checks.

use rustc_hash::FxHashSet;
use serde_json::{Map, Value};

use crate::project::automation::{CHECK_ID, is_configured};
use crate::project::repository::loading::Project;
use crate::project::repository::manifests::{array, nested_table, parse_toml, table};
use crate::project::repository::paths::basename;
use crate::project::repository::tools::{Ecosystem, tool};
use crate::project::strictness::strictness::{UnverifiedConfigError, resolve_local_relative, unverified_finding};
use crate::reports::findings::{Finding, Severity};

const PYPROJECT: &str = "pyproject.toml";
const REQUIRED_RULES: &[&str] = &[
    "S", "ASYNC", "DTZ", "G", "T20", "FBT", "BLE", "ARG", "ERA", "B", "UP", "RUF", "PLC0415",
];
const RULE_SATISFIERS: &[(&str, &[&str])] = &[("PLC0415", &["PLC0415", "PLC", "PL"])];
const RUFF_FIX: &str = "select or extend-select the S, ASYNC, DTZ, G, T20, FBT, BLE, ARG, ERA, B, UP, RUF, and PLC0415 rule sets (or \"ALL\")";
const UNIVERSAL_PER_FILE_PATTERNS: &[&str] = &[
    "*",
    "**",
    "*.py",
    "**/*.py",
    "src/**",
    "src/**/*.py",
    "src/*.py",
    "app/**",
    "app/**/*.py",
    "app/*.py",
];
const BROAD_RUFF_EXCLUDES: &[&str] = &[
    "*", "**", "*.py", "**/*.py", "src", "src/*", "src/**", "app", "app/*", "app/**",
];
const RESET_BY_SELECT: &[&str] = &["ignore", "extend-select", "extend-ignore"];

/// Configured Ruff file, preferring dedicated files over pyproject.
pub fn config_path(project: &Project) -> String {
    let ruff = tool("ruff").expect("ruff tool");
    for name in ruff.config_files {
        if project.entries.contains(*name) {
            return (*name).to_string();
        }
    }
    PYPROJECT.to_string()
}

fn read_ruff_table(project: &Project, path: &str) -> Result<Map<String, Value>, UnverifiedConfigError> {
    if path == PYPROJECT {
        if let Some(manifest) = project.root_manifest(Ecosystem::Python) {
            return Ok(table(&manifest.settings, "ruff"));
        }
    }
    let Some(text) = project.reader.text(path) else {
        return Err(UnverifiedConfigError::new(path, format!("{path} is unreadable")));
    };
    let document = parse_toml(&text)
        .map_err(|error| UnverifiedConfigError::new(path, format!("{path} is not valid TOML ({error})")))?;
    if basename(path) == PYPROJECT {
        Ok(nested_table(&nested_table(&document, "tool"), "ruff"))
    } else {
        Ok(document)
    }
}

/// Effective Ruff settings after following `extend` chains.
pub fn lint_settings(
    project: &Project,
    path: &str,
    visited: &FxHashSet<String>,
) -> Result<Map<String, Value>, UnverifiedConfigError> {
    if visited.is_empty() {
        if let Some(cached) = project.ruff_cache.borrow().get(path) {
            return Ok(cached.clone());
        }
    }
    if visited.contains(path) {
        return Err(UnverifiedConfigError::new(
            path,
            format!("the extend chain of {path} is circular"),
        ));
    }
    let settings = read_ruff_table(project, path)?;
    let extended = settings.get("extend");
    let result = match extended {
        None => settings.clone(),
        Some(Value::String(reference)) => {
            let mut next_visited = visited.clone();
            next_visited.insert(path.to_string());
            let base = resolve_local_relative(project, path, reference, &[""])?;
            let base_settings = lint_settings(project, &base, &next_visited)?;
            merged_settings(&base_settings, &settings)
        }
        Some(_) => {
            return Err(UnverifiedConfigError::new(
                path,
                format!("the extend setting of {path} is not a path"),
            ));
        }
    };
    if visited.is_empty() {
        project.ruff_cache.borrow_mut().insert(path.to_string(), result.clone());
    }
    Ok(result)
}

fn merge_per_file(parent: &Map<String, Value>, child: &Map<String, Value>) -> Map<String, Value> {
    let mut accumulated = parent.clone();
    for (pattern, rules) in child {
        let inherited = accumulated.get(pattern);
        let merged = match (inherited, rules) {
            (Some(Value::Array(inherited)), Value::Array(rules)) => {
                let mut values = inherited.clone();
                values.extend(rules.iter().cloned());
                Value::Array(values)
            }
            _ => rules.clone(),
        };
        accumulated.insert(pattern.clone(), merged);
    }
    accumulated
}

/// Merge a child Ruff configuration over an inherited base.
pub fn merged_settings(base: &Map<String, Value>, settings: &Map<String, Value>) -> Map<String, Value> {
    if !settings.contains_key("lint") {
        let mut merged = base.clone();
        merged.extend(settings.iter().map(|(key, value)| (key.clone(), value.clone())));
        return merged;
    }
    let child = table(settings, "lint");
    let parent = table(base, "lint");
    let inherited = if child.contains_key("select") {
        let mut filtered = parent.clone();
        filtered.retain(|key, _| !RESET_BY_SELECT.contains(&key.as_str()));
        filtered
    } else {
        parent.clone()
    };
    let mut lint = inherited.clone();
    lint.extend(child.iter().map(|(key, value)| (key.clone(), value.clone())));
    for key in ["extend-select", "extend-ignore"] {
        let mut values = array(&inherited, key);
        values.extend(array(&child, key));
        lint.insert(key.to_string(), Value::Array(values));
    }
    lint.insert(
        "extend-per-file-ignores".to_string(),
        Value::Object(merge_per_file(
            &table(&parent, "extend-per-file-ignores"),
            &table(&child, "extend-per-file-ignores"),
        )),
    );
    let mut merged = base.clone();
    merged.extend(settings.iter().map(|(key, value)| (key.clone(), value.clone())));
    merged.insert("lint".to_string(), Value::Object(lint));
    merged
}

fn rule_satisfied(rule: &str, selected: &FxHashSet<String>, ignored: &FxHashSet<String>, select_all: bool) -> bool {
    let (selected_any, ignored_any) = match RULE_SATISFIERS.iter().find(|(name, _)| *name == rule) {
        Some((_, codes)) => (
            select_all || codes.iter().any(|code| selected.contains(*code)),
            codes.iter().any(|code| ignored.contains(*code)),
        ),
        None => (select_all || selected.contains(rule), ignored.contains(rule)),
    };
    selected_any && !ignored_any
}

/// Required rule sets that the effective configuration does not enable.
pub fn missing_rules(settings: &Map<String, Value>) -> Vec<String> {
    let lint = table(settings, "lint");
    let selected: FxHashSet<String> = array(&lint, "select")
        .into_iter()
        .chain(array(&lint, "extend-select"))
        .filter_map(|value| value.as_str().map(str::to_string))
        .collect();
    let mut ignored: FxHashSet<String> = array(&lint, "ignore")
        .into_iter()
        .chain(array(&lint, "extend-ignore"))
        .filter_map(|value| value.as_str().map(str::to_string))
        .collect();
    for mapping in [
        table(&lint, "per-file-ignores"),
        table(&lint, "extend-per-file-ignores"),
    ] {
        for (pattern, rules) in mapping {
            if !UNIVERSAL_PER_FILE_PATTERNS.contains(&pattern.as_str()) {
                continue;
            }
            if let Value::Array(rules) = rules {
                ignored.extend(rules.iter().filter_map(Value::as_str).map(str::to_string));
            }
        }
    }
    let select_all = selected.contains("ALL") && !ignored.contains("ALL");
    REQUIRED_RULES
        .iter()
        .filter(|rule| !rule_satisfied(rule, &selected, &ignored, select_all))
        .map(|rule| (*rule).to_string())
        .collect()
}

fn has_broad_exclude(settings: &Map<String, Value>) -> bool {
    array(settings, "exclude")
        .into_iter()
        .chain(array(settings, "extend-exclude"))
        .filter_map(|value| value.as_str().map(str::to_string))
        .any(|pattern| BROAD_RUFF_EXCLUDES.contains(&pattern.trim().trim_end_matches('/')))
}

/// Ruff rule-set findings for a configured project.
pub fn ruff_shortfall(project: &Project) -> Vec<Finding> {
    let ruff = tool("ruff").expect("ruff tool");
    let Some(manifest) = project.root_manifest(ruff.ecosystem) else {
        return Vec::new();
    };
    let entries: FxHashSet<String> = project.entries.iter().cloned().collect();
    if !is_configured(ruff, std::slice::from_ref(manifest), &entries) {
        return Vec::new();
    }
    let path = config_path(project);
    let settings = match lint_settings(project, &path, &FxHashSet::default()) {
        Ok(settings) => settings,
        Err(error) => {
            return vec![unverified_finding(
                project,
                &error.path,
                format!("cannot verify that the Ruff rule sets are configured: {}", error.reason),
            )];
        }
    };
    let mut findings = Vec::new();
    if has_broad_exclude(&settings) {
        findings.push(Finding::code(
            project.shown(&path),
            1,
            CHECK_ID,
            Severity::Error,
            "Ruff excludes source directories broadly; remove broad source patterns from exclude/extend-exclude",
        ));
    }
    let missing = missing_rules(&settings);
    if !missing.is_empty() {
        findings.push(Finding::code(
            project.shown(&path),
            1,
            CHECK_ID,
            Severity::Error,
            format!(
                "Ruff does not enable the required rule sets ({}); {RUFF_FIX}",
                missing.join(", ")
            ),
        ));
    }
    findings
}
