//! mypy annotation enforcement probe.

use std::sync::LazyLock;

use regex::Regex;
use rustc_hash::FxHashSet;
use serde_json::{Map, Value};

use crate::project::repository::loading::Project;
use crate::project::repository::manifests::{table, truthy};
use crate::project::repository::tools::Ecosystem;
use crate::project::strictness::annotations::scope::{code_overrides, codes, has_option, verify_source_scope};
use crate::project::strictness::python_strictness::{boolean, mypy_configuration, parse_mypy_ini};
use crate::project::strictness::strictness::UnverifiedConfigError;

const ERROR_CODE: &str = "no-untyped-def";
const UNSUPPORTED: &[&str] = &["--config-file", "--exclude", "--exclude-gitignore", "--shadow-file"];
const NON_GATING: &[&str] = &["--help", "-h", "--version", "-V"];
const TOML_SUFFIX: &str = ".toml";

static ERROR_CODE_PATTERN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[a-z]+(?:-[a-z]+)*$").expect("valid regex"));

type MypyConfig = (String, Map<String, Value>, Vec<Map<String, Value>>);

fn toml_configuration(project: &Project, path: &str) -> Result<MypyConfig, UnverifiedConfigError> {
    let manifest = project.root_manifest(Ecosystem::Python);
    let settings = manifest
        .map(|manifest| table(&manifest.settings, "mypy"))
        .unwrap_or_default();
    let overrides = match settings.get("overrides") {
        None => Vec::new(),
        Some(Value::Array(values)) => {
            let mut tables = Vec::new();
            for value in values {
                match value {
                    Value::Object(entry) => tables.push(entry.clone()),
                    _ => {
                        return Err(UnverifiedConfigError::new(
                            path,
                            "mypy module overrides cannot be parsed",
                        ));
                    }
                }
            }
            tables
        }
        Some(_) => {
            return Err(UnverifiedConfigError::new(
                path,
                "mypy module overrides cannot be parsed",
            ));
        }
    };
    Ok((path.to_string(), settings, overrides))
}

fn configuration(project: &Project) -> Result<MypyConfig, UnverifiedConfigError> {
    let (path, _) = mypy_configuration(project)?;
    if path.ends_with(TOML_SUFFIX) {
        return toml_configuration(project, &path);
    }
    let parser = parse_mypy_ini(project, &path)?;
    let settings: Map<String, Value> = if parser.has_section("mypy") {
        parser
            .section("mypy")
            .into_iter()
            .map(|(key, value)| (key, Value::String(value)))
            .collect()
    } else {
        Map::new()
    };
    let overrides: Vec<Map<String, Value>> = parser
        .sections()
        .into_iter()
        .filter(|(name, _)| name.starts_with("mypy-"))
        .map(|(_, values)| {
            values
                .into_iter()
                .map(|(key, value)| (key, Value::String(value)))
                .collect()
        })
        .collect();
    Ok((path, settings, overrides))
}

fn disabled(settings: &Map<String, Value>) -> bool {
    let ignored: FxHashSet<String> = codes(settings.get("disable_error_code")).into_iter().collect();
    let enabled: FxHashSet<String> = codes(settings.get("enable_error_code")).into_iter().collect();
    boolean(settings.get("disallow_untyped_defs")) == Some(false)
        || boolean(settings.get("ignore_errors")) == Some(true)
        || (ignored.contains(ERROR_CODE) && !enabled.contains(ERROR_CODE))
        || settings.get("follow_imports").and_then(Value::as_str) == Some("skip")
}

/// Shortfall when the gate does not enforce explicit mypy annotations.
pub fn mypy_annotations(project: &Project, arguments: &[String]) -> Result<Option<String>, UnverifiedConfigError> {
    if has_option(arguments, NON_GATING) {
        return Ok(Some("mypy is invoked without checking definitions".to_string()));
    }
    if has_option(arguments, UNSUPPORTED) {
        return Err(UnverifiedConfigError::new(
            "Makefile",
            "mypy configuration or source overrides need review",
        ));
    }
    verify_source_scope(project, arguments, false)?;
    let (path, settings, overrides) = configuration(project)?;
    let mut error_codes = codes(settings.get("disable_error_code"));
    error_codes.extend(codes(settings.get("enable_error_code")));
    if error_codes.iter().any(|code| !ERROR_CODE_PATTERN.is_match(code)) {
        return Err(UnverifiedConfigError::new(
            path,
            "mypy error-code settings are not statically readable error codes",
        ));
    }
    if overrides.iter().any(disabled) {
        return Err(UnverifiedConfigError::new(
            path,
            "mypy module overrides disable annotation enforcement",
        ));
    }
    if truthy(settings.get("exclude")) || boolean(settings.get("exclude_gitignore")) == Some(true) {
        return Err(UnverifiedConfigError::new(path, "mypy file exclusions need review"));
    }
    let mut effective = settings.clone();
    if arguments
        .iter()
        .any(|argument| argument == "--strict" || argument == "--disallow-untyped-defs")
    {
        effective.insert("disallow_untyped_defs".to_string(), Value::Bool(true));
    }
    if arguments.iter().any(|argument| argument == "--allow-untyped-defs") {
        effective.insert("disallow_untyped_defs".to_string(), Value::Bool(false));
    }
    for (name, values) in code_overrides(arguments, &["disable-error-code", "enable-error-code"])? {
        let key = name.replace('-', "_");
        let mut merged = codes(effective.get(&key));
        merged.extend(values);
        effective.insert(key, Value::Array(merged.into_iter().map(Value::String).collect()));
    }
    let strict =
        arguments.iter().any(|argument| argument == "--strict") || boolean(settings.get("strict")) == Some(true);
    if disabled(&effective) || !(strict || boolean(effective.get("disallow_untyped_defs")) == Some(true)) {
        return Ok(Some(
            "mypy does not enforce untyped definitions (no-untyped-def)".to_string(),
        ));
    }
    Ok(None)
}
