mod scope;

use std::collections::BTreeMap;

use serde_json::{Map, Value};

use crate::project::repository::manifests::table;
use crate::project::repository::{loading::Project, paths::contains_word};
use crate::project::strictness::annotations::scope::{
    UNIVERSAL_PATTERNS, code_overrides, codes, has_option, option_values, verify_source_scope,
};
use crate::project::strictness::linting::ruff::{config_path, lint_settings};
use crate::project::strictness::linting::shared::UnverifiedConfigError as ConfigError;

const NON_GATING: &str =
    "--exit-zero -e --fix-only --diff --show-settings --show-files --add-noqa --add-ignore --help -h";
const SELECTION_OPTIONS: &str = "select extend-select ignore extend-ignore";
const LEGACY_LINT_KEYS: &str =
    "select extend-select ignore extend-ignore per-file-ignores extend-per-file-ignores flake8-annotations";
const ANNOTATION_RULES: &str = "ANN001 ANN002 ANN003 ANN201 ANN202 ANN204 ANN205 ANN206";
const SUPPRESSIONS: &str = "ignore-fully-untyped suppress-dummy-args suppress-none-returning mypy-init-return";
type Settings = Map<String, Value>;
type CheckResult<T> = Result<T, ConfigError>;
type Overrides = BTreeMap<String, Vec<String>>;
fn base_settings(project: &Project, path: &str, arguments: &[String]) -> CheckResult<Settings> {
    if arguments.iter().any(|argument| argument == "--isolated") {
        return Ok(Map::new());
    }
    lint_settings(project, path, &rustc_hash::FxHashSet::default())
}
fn apply_overrides(lint: &mut Settings, overrides: Overrides) {
    for (name, values) in overrides {
        let extend = name == "extend-select" || name == "extend-ignore";
        let mut merged = if extend { codes(lint.get(&name)) } else { Vec::new() };
        merged.extend(values);
        lint.insert(name, Value::Array(merged.into_iter().map(Value::String).collect()));
    }
}
fn effective_settings(project: &Project, arguments: &[String]) -> CheckResult<(String, Settings)> {
    let path = config_path(project);
    let mut settings = base_settings(project, &path, arguments)?;
    if LEGACY_LINT_KEYS
        .split_whitespace()
        .any(|key| settings.contains_key(key))
    {
        return Err(ConfigError::new(
            &path,
            "legacy top-level Ruff lint settings need review",
        ));
    }
    let mut lint = table(&settings, "lint");
    if !option_values(arguments, "--select")?.is_empty() {
        lint.retain(|key, _| !contains_word(SELECTION_OPTIONS, key.as_str()));
    }
    let overrides = code_overrides(arguments, SELECTION_OPTIONS)?;
    apply_overrides(&mut lint, overrides);
    settings.insert("lint".to_string(), Value::Object(lint));
    Ok((path, settings))
}
pub fn specificity(rule: &str, selectors: &[String]) -> i32 {
    selectors
        .iter()
        .filter(|selector| rule.starts_with(selector.as_str()) || selector.as_str() == "ALL")
        .map(|selector| selector.chars().count() as i32 * i32::from(selector != "ALL"))
        .max()
        .unwrap_or(-1)
}
fn mapping_shortfall(mapping: &Settings, path: &str) -> CheckResult<Option<String>> {
    for (pattern, raw) in mapping {
        let ignored = codes(Some(raw));
        let annotation_ignored = ANNOTATION_RULES
            .split_whitespace()
            .any(|rule| specificity(rule, &ignored) >= 0);
        if !annotation_ignored {
            continue;
        }
        if UNIVERSAL_PATTERNS.contains(&pattern.as_str()) {
            return Ok(Some("Ruff ignores annotation rules for every Python file".to_string()));
        }
        return Err(ConfigError::new(
            path,
            format!("Ruff excludes annotation rules for {pattern}"),
        ));
    }
    Ok(None)
}
fn per_file_shortfall(lint: &Settings, path: &str) -> CheckResult<Option<String>> {
    for mapping in [table(lint, "per-file-ignores"), table(lint, "extend-per-file-ignores")] {
        if let Some(shortfall) = mapping_shortfall(&mapping, path)? {
            return Ok(Some(shortfall));
        }
    }
    Ok(None)
}
fn missing_annotations(lint: &Settings) -> Vec<&str> {
    let selected = [codes(lint.get("select")), codes(lint.get("extend-select"))].concat();
    let ignored = [codes(lint.get("ignore")), codes(lint.get("extend-ignore"))].concat();
    ANNOTATION_RULES
        .split_whitespace()
        .filter(|rule| specificity(rule, &selected) <= specificity(rule, &ignored))
        .collect()
}
fn disabled_suppressions(lint: &Settings) -> Vec<&str> {
    let suppressions = table(lint, "flake8-annotations");
    SUPPRESSIONS
        .split_whitespace()
        .filter(|name| suppressions.get(*name) == Some(&Value::Bool(true)))
        .collect()
}
fn annotation_shortfall(settings: &Settings, path: &str) -> CheckResult<Option<String>> {
    let lint = table(settings, "lint");
    let missing = missing_annotations(&lint);
    if !missing.is_empty() {
        return Ok(Some(format!("Ruff does not enforce {}", missing.join(", "))));
    }
    let disabled = disabled_suppressions(&lint);
    if !disabled.is_empty() {
        return Ok(Some(format!(
            "Ruff suppresses annotations with {}",
            disabled.join(", ")
        )));
    }
    per_file_shortfall(&lint, path)
}
pub fn ruff_annotations(project: &Project, arguments: &[String]) -> Result<Option<String>, ConfigError> {
    if has_option(arguments, NON_GATING) {
        return Ok(Some("Ruff is invoked without enforcing its findings".to_string()));
    }
    let (path, settings) = effective_settings(project, arguments)?;
    scope::scoped_settings(project, &path, &settings, arguments)?;
    verify_source_scope(project, arguments, true)?;
    scope::verify_gitignore_scope(project, arguments, &settings)?;
    annotation_shortfall(&settings, &path)
}
