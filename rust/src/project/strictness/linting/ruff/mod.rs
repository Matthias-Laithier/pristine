mod rules;

pub use rules::missing_rules;

use rustc_hash::FxHashSet;
use serde_json::{Map, Value};

use crate::project::automation::is_configured;
use crate::project::repository::loading::Project;
use crate::project::repository::manifests::{array, nested_table, parse_toml, table};
use crate::project::repository::paths::basename;
use crate::project::repository::tools::{Ecosystem, tool};
use crate::project::strictness::linting::shared::{
    UnverifiedConfigError as ConfigError, error_finding, resolve_local_relative, unverified_finding,
};
use crate::reports::findings::Finding;

const PYPROJECT: &str = "pyproject.toml";
const RUFF_FIX: &str = "select or extend-select the S, ASYNC, DTZ, G, T20, FBT, BLE, ARG, ERA, B, UP, RUF, and PLC0415 rule sets (or \"ALL\")";
const RESET_BY_SELECT: &[&str] = &["ignore", "extend-select", "extend-ignore"];
type Settings = Map<String, Value>;
type CheckResult<T> = Result<T, ConfigError>;
pub fn config_path(project: &Project) -> String {
    let Some(ruff) = tool("ruff") else {
        return PYPROJECT.to_string();
    };
    ruff.config_files
        .iter()
        .find(|name| project.entries.contains(**name))
        .map_or_else(|| PYPROJECT.to_string(), |name| (*name).to_string())
}
fn read_ruff_table(project: &Project, path: &str) -> CheckResult<Settings> {
    if path == PYPROJECT {
        if let Some(manifest) = project.root_manifest(Ecosystem::Python) {
            return Ok(table(&manifest.settings, "ruff"));
        }
    }
    let Some(text) = project.reader.text(path) else {
        return Err(ConfigError::new(path, format!("{path} is unreadable")));
    };
    let document =
        parse_toml(&text).map_err(|error| ConfigError::new(path, format!("{path} is not valid TOML ({error})")))?;
    if basename(path) == PYPROJECT {
        Ok(nested_table(&nested_table(&document, "tool"), "ruff"))
    } else {
        Ok(document)
    }
}
fn extended_settings(
    project: &Project,
    path: &str,
    visited: &FxHashSet<String>,
    settings: &Settings,
) -> CheckResult<Settings> {
    match settings.get("extend") {
        None => Ok(settings.clone()),
        Some(Value::String(reference)) => {
            let mut next_visited = visited.clone();
            next_visited.insert(path.to_string());
            let base = resolve_local_relative(project, path, reference, &[""])?;
            let base_settings = lint_settings(project, &base, &next_visited)?;
            Ok(merged_settings(&base_settings, settings))
        }
        Some(_) => Err(ConfigError::new(
            path,
            format!("the extend setting of {path} is not a path"),
        )),
    }
}
pub fn lint_settings(
    project: &Project,
    path: &str,
    visited: &FxHashSet<String>,
) -> Result<Map<String, Value>, ConfigError> {
    if let Some(cached) = project.ruff_cache.borrow().get(path).filter(|_| visited.is_empty()) {
        return Ok(cached.clone());
    }
    if visited.contains(path) {
        return Err(ConfigError::new(
            path,
            format!("the extend chain of {path} is circular"),
        ));
    }
    let settings = read_ruff_table(project, path)?;
    let result = extended_settings(project, path, visited, &settings)?;
    if visited.is_empty() {
        project.ruff_cache.borrow_mut().insert(path.to_string(), result.clone());
    }
    Ok(result)
}
fn merge_per_file(parent: &Settings, child: &Settings) -> Settings {
    let mut accumulated = parent.clone();
    for (pattern, rules) in child {
        let merged = match (accumulated.get(pattern), rules) {
            (Some(Value::Array(inherited)), Value::Array(rules)) => {
                Value::Array([inherited.as_slice(), rules.as_slice()].concat())
            }
            _ => rules.clone(),
        };
        accumulated.insert(pattern.clone(), merged);
    }
    accumulated
}
fn inherited_lint(parent: &Settings, child: &Settings) -> Settings {
    let mut filtered = parent.clone();
    if child.contains_key("select") {
        filtered.retain(|key, _| !RESET_BY_SELECT.contains(&key.as_str()));
    }
    filtered
}
fn merged_lint(base: &Settings, settings: &Settings) -> Settings {
    let child = table(settings, "lint");
    let parent = table(base, "lint");
    let inherited = inherited_lint(&parent, &child);
    let mut lint = inherited.clone();
    lint.extend(child.clone());
    for key in ["extend-select", "extend-ignore"] {
        let values = [array(&inherited, key), array(&child, key)].concat();
        lint.insert(key.to_string(), Value::Array(values));
    }
    lint.insert(
        "extend-per-file-ignores".to_string(),
        Value::Object(merge_per_file(
            &table(&parent, "extend-per-file-ignores"),
            &table(&child, "extend-per-file-ignores"),
        )),
    );
    lint
}
pub fn merged_settings(base: &Map<String, Value>, settings: &Map<String, Value>) -> Map<String, Value> {
    let mut merged = base.clone();
    merged.extend(settings.clone());
    if settings.contains_key("lint") {
        merged.insert("lint".to_string(), Value::Object(merged_lint(base, settings)));
    }
    merged
}
fn rule_findings(project: &Project, path: &str, settings: &Settings) -> Vec<Finding> {
    let mut findings = Vec::new();
    if rules::has_broad_exclude(settings) {
        findings.push(error_finding(
            project,
            path,
            "Ruff excludes source directories broadly; remove broad source patterns from exclude/extend-exclude",
        ));
    }
    let missing = rules::missing_rules(settings);
    if !missing.is_empty() {
        findings.push(error_finding(
            project,
            path,
            format!(
                "Ruff does not enable the required rule sets ({}); {RUFF_FIX}",
                missing.join(", ")
            ),
        ));
    }
    findings
}
pub fn ruff_shortfall(project: &Project) -> Vec<Finding> {
    let Some(ruff) = tool("ruff") else {
        return Vec::new();
    };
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
    rule_findings(project, &path, &settings)
}
