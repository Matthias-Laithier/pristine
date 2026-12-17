//! Ruff annotation enforcement probe.

use serde_json::{Map, Value};

use crate::project::repository::loading::Project;
use crate::project::repository::manifests::{array, table};
use crate::project::strictness::annotations::scope::{
    UNIVERSAL_PATTERNS, code_overrides, codes, gitignore_patterns, has_option, option_values, verify_source_scope,
};
use crate::project::strictness::linting::ruff::{config_path, lint_settings};
use crate::project::strictness::strictness::UnverifiedConfigError;

const ANNOTATION_RULES: &[&str] = &[
    "ANN001", "ANN002", "ANN003", "ANN201", "ANN202", "ANN204", "ANN205", "ANN206",
];
const SUPPRESSIONS: &[&str] = &[
    "ignore-fully-untyped",
    "suppress-dummy-args",
    "suppress-none-returning",
    "mypy-init-return",
];
const NON_GATING: &[&str] = &[
    "--exit-zero",
    "-e",
    "--fix-only",
    "--diff",
    "--show-settings",
    "--show-files",
    "--add-noqa",
    "--add-ignore",
    "--help",
    "-h",
];
const UNSUPPORTED: &[&str] = &[
    "--config",
    "--per-file-ignores",
    "--extend-per-file-ignores",
    "--extension",
];
const EXCLUDES: &[&str] = &["--exclude", "--extend-exclude"];
const SELECTION_OPTIONS: &[&str] = &["select", "extend-select", "ignore", "extend-ignore"];
const LEGACY_LINT_KEYS: &[&str] = &[
    "select",
    "extend-select",
    "ignore",
    "extend-ignore",
    "per-file-ignores",
    "extend-per-file-ignores",
    "flake8-annotations",
];
const NESTED_CONFIG_NAMES: &[&str] = &["ruff.toml", ".ruff.toml", "pyproject.toml"];

/// Specificity of a rule against selection patterns.
pub fn specificity(rule: &str, selectors: &[String]) -> i32 {
    selectors
        .iter()
        .filter(|selector| rule.starts_with(selector.as_str()) || selector.as_str() == "ALL")
        .map(|selector| {
            if selector == "ALL" {
                0
            } else {
                selector.chars().count() as i32
            }
        })
        .max()
        .unwrap_or(-1)
}

fn effective_settings(
    project: &Project,
    arguments: &[String],
) -> Result<(String, Map<String, Value>), UnverifiedConfigError> {
    let path = config_path(project);
    let mut settings = if arguments.iter().any(|argument| argument == "--isolated") {
        Map::new()
    } else {
        lint_settings(project, &path, &rustc_hash::FxHashSet::default())?
    };
    if LEGACY_LINT_KEYS.iter().any(|key| settings.contains_key(*key)) {
        return Err(UnverifiedConfigError::new(
            &path,
            "legacy top-level Ruff lint settings need review",
        ));
    }
    let mut lint = table(&settings, "lint");
    if !option_values(arguments, "--select")?.is_empty() {
        lint.retain(|key, _| !SELECTION_OPTIONS.contains(&key.as_str()));
    }
    let overrides = code_overrides(arguments, SELECTION_OPTIONS)?;
    for name in ["extend-select", "extend-ignore"] {
        if let Some(values) = overrides.get(name) {
            let mut merged = codes(lint.get(name));
            merged.extend(values.iter().cloned());
            lint.insert(
                (*name).to_string(),
                Value::Array(merged.into_iter().map(Value::String).collect()),
            );
        }
    }
    for (name, values) in overrides {
        if name == "extend-select" || name == "extend-ignore" {
            continue;
        }
        lint.insert(name, Value::Array(values.into_iter().map(Value::String).collect()));
    }
    settings.insert("lint".to_string(), Value::Object(lint));
    Ok((path, settings))
}

fn per_file_shortfall(lint: &Map<String, Value>, path: &str) -> Result<Option<String>, UnverifiedConfigError> {
    let mappings = [table(lint, "per-file-ignores"), table(lint, "extend-per-file-ignores")];
    for mapping in &mappings {
        for (pattern, raw) in mapping {
            let ignored = codes(Some(raw));
            if ignored.is_empty() || !ANNOTATION_RULES.iter().any(|rule| specificity(rule, &ignored) >= 0) {
                continue;
            }
            if UNIVERSAL_PATTERNS.contains(&pattern.as_str()) {
                return Ok(Some("Ruff ignores annotation rules for every Python file".to_string()));
            }
            return Err(UnverifiedConfigError::new(
                path,
                format!("Ruff excludes annotation rules for {pattern}"),
            ));
        }
    }
    Ok(None)
}

fn scoped_settings(
    project: &Project,
    path: &str,
    settings: &Map<String, Value>,
    arguments: &[String],
) -> Result<(), UnverifiedConfigError> {
    if has_option(arguments, UNSUPPORTED) {
        return Err(UnverifiedConfigError::new(
            "Makefile",
            "Ruff configuration overrides are not statically supported",
        ));
    }
    if has_option(arguments, EXCLUDES)
        || !array(settings, "exclude").is_empty()
        || !array(settings, "extend-exclude").is_empty()
    {
        return Err(UnverifiedConfigError::new(path, "Ruff file exclusions need review"));
    }
    if !array(&table(settings, "lint"), "exclude").is_empty() {
        return Err(UnverifiedConfigError::new(path, "Ruff lint exclusions need review"));
    }
    if !arguments.iter().any(|argument| argument == "--isolated") {
        let nested: Vec<&String> = project
            .files
            .iter()
            .filter(|name| name.contains('/'))
            .filter(|name| {
                let basename = name.rsplit('/').next().unwrap_or(name);
                NESTED_CONFIG_NAMES.contains(&basename)
            })
            .collect();
        if !nested.is_empty() {
            let joined = nested.iter().map(|path| path.as_str()).collect::<Vec<_>>().join(", ");
            return Err(UnverifiedConfigError::new(
                path,
                format!("nested Python configuration needs review: {joined}"),
            ));
        }
    }
    Ok(())
}

fn verify_gitignore_scope(
    project: &Project,
    arguments: &[String],
    settings: &Map<String, Value>,
) -> Result<(), UnverifiedConfigError> {
    if arguments.iter().any(|argument| argument == "--no-respect-gitignore")
        || settings.get("respect-gitignore") == Some(&Value::Bool(false))
    {
        return Ok(());
    }
    let ignores: Vec<&String> = project
        .files
        .iter()
        .filter(|path| path.rsplit('/').next().unwrap_or(path) == ".gitignore")
        .collect();
    if ignores.is_empty() {
        return Ok(());
    }
    let sources: Vec<&String> = project
        .files
        .iter()
        .filter(|path| path.ends_with(".py") || path.ends_with(".pyi"))
        .collect();
    for ignore_path in ignores {
        let Some(text) = project.reader.text(ignore_path) else {
            return Err(UnverifiedConfigError::new(
                ignore_path,
                "Git ignore rules are unreadable",
            ));
        };
        let parent = match ignore_path.rfind('/') {
            Some(index) => &ignore_path[..index],
            None => "",
        };
        let prefix = if parent.is_empty() {
            String::new()
        } else {
            format!("{parent}/")
        };
        let relative: Vec<String> = sources
            .iter()
            .filter(|source| source.starts_with(&prefix))
            .map(|source| source[prefix.len()..].to_string())
            .collect();
        if !relative.is_empty()
            && crate::project::strictness::annotations::scope::excluded_python_sources(
                &relative,
                &gitignore_patterns(&text),
            )
        {
            return Err(UnverifiedConfigError::new(
                ignore_path,
                "Git ignore rules may exclude discovered Python source from Ruff",
            ));
        }
    }
    Ok(())
}

/// Shortfall when the gate's Ruff invocation does not enforce annotations.
pub fn ruff_annotations(project: &Project, arguments: &[String]) -> Result<Option<String>, UnverifiedConfigError> {
    if has_option(arguments, NON_GATING) {
        return Ok(Some("Ruff is invoked without enforcing its findings".to_string()));
    }
    let (path, settings) = effective_settings(project, arguments)?;
    scoped_settings(project, &path, &settings, arguments)?;
    verify_source_scope(project, arguments, true)?;
    verify_gitignore_scope(project, arguments, &settings)?;
    let lint = table(&settings, "lint");
    let mut selected = codes(lint.get("select"));
    selected.extend(codes(lint.get("extend-select")));
    let mut ignored = codes(lint.get("ignore"));
    ignored.extend(codes(lint.get("extend-ignore")));
    let missing: Vec<&str> = ANNOTATION_RULES
        .iter()
        .copied()
        .filter(|rule| specificity(rule, &selected) <= specificity(rule, &ignored))
        .collect();
    if !missing.is_empty() {
        return Ok(Some(format!("Ruff does not enforce {}", missing.join(", "))));
    }
    let suppressions = table(&lint, "flake8-annotations");
    let disabled: Vec<&str> = SUPPRESSIONS
        .iter()
        .copied()
        .filter(|name| suppressions.get(*name) == Some(&Value::Bool(true)))
        .collect();
    if !disabled.is_empty() {
        return Ok(Some(format!(
            "Ruff suppresses annotations with {}",
            disabled.join(", ")
        )));
    }
    per_file_shortfall(&lint, &path)
}
