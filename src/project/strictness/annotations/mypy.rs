use rustc_hash::FxHashSet;
use serde_json::{Map, Value};

use crate::project::repository::loading::Project;
use crate::project::repository::manifests::{table, truthy};
use crate::project::repository::tools::Ecosystem;
use crate::project::strictness::annotations::scope::{code_overrides, codes, has_option, verify_source_scope};
use crate::project::strictness::linting::shared::UnverifiedConfigError as ConfigError;
use crate::project::strictness::python_strictness::{boolean, mypy_configuration, parse_mypy_ini};

const ERROR_CODE: &str = "no-untyped-def";
const UNSUPPORTED: &str = "--config-file --exclude --exclude-gitignore --shadow-file";
const NON_GATING: &str = "--help -h --version -V";
const TOML_SUFFIX: &str = ".toml";
type Settings = Map<String, Value>;
type MypyConfig = (String, Settings, Vec<Settings>);
fn override_error(path: &str) -> ConfigError {
    ConfigError::new(path, "mypy module overrides cannot be parsed")
}
fn override_table(value: &Value, path: &str) -> Result<Settings, ConfigError> {
    value.as_object().cloned().ok_or_else(|| override_error(path))
}
fn toml_overrides(settings: &Settings, path: &str) -> Result<Vec<Settings>, ConfigError> {
    match settings.get("overrides") {
        None => Ok(Vec::new()),
        Some(Value::Array(values)) => values.iter().map(|value| override_table(value, path)).collect(),
        Some(_) => Err(override_error(path)),
    }
}
fn toml_configuration(project: &Project, path: &str) -> Result<MypyConfig, ConfigError> {
    let manifest = project.root_manifest(Ecosystem::Python);
    let settings = manifest.map_or_else(Map::new, |manifest| table(&manifest.settings, "mypy"));
    let overrides = toml_overrides(&settings, path)?;
    Ok((path.to_string(), settings, overrides))
}
fn configuration(project: &Project) -> Result<MypyConfig, ConfigError> {
    let (path, _) = mypy_configuration(project)?;
    if path.ends_with(TOML_SUFFIX) {
        return toml_configuration(project, &path);
    }
    let parser = parse_mypy_ini(project, &path)?;
    let settings: Settings = if parser.has_section("mypy") {
        parser
            .section("mypy")
            .into_iter()
            .map(|(key, value)| (key, Value::String(value)))
            .collect()
    } else {
        Map::new()
    };
    let overrides: Vec<Settings> = parser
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
fn disabled(settings: &Settings) -> bool {
    let ignored: FxHashSet<String> = codes(settings.get("disable_error_code")).into_iter().collect();
    let enabled: FxHashSet<String> = codes(settings.get("enable_error_code")).into_iter().collect();
    boolean(settings.get("disallow_untyped_defs")) == Some(false)
        || boolean(settings.get("ignore_errors")) == Some(true)
        || (ignored.contains(ERROR_CODE) && !enabled.contains(ERROR_CODE))
        || settings.get("follow_imports").and_then(Value::as_str) == Some("skip")
}
fn readable_error_code(code: &str) -> bool {
    code.split('-')
        .all(|part| !part.is_empty() && part.chars().all(|character| character.is_ascii_lowercase()))
}
fn validate_configuration(path: &str, settings: &Settings, overrides: &[Settings]) -> Result<(), ConfigError> {
    let mut error_codes = codes(settings.get("disable_error_code"));
    error_codes.extend(codes(settings.get("enable_error_code")));
    if error_codes.iter().any(|code| !readable_error_code(code)) {
        return Err(ConfigError::new(
            path,
            "mypy error-code settings are not statically readable error codes",
        ));
    }
    if overrides.iter().any(disabled) {
        return Err(ConfigError::new(
            path,
            "mypy module overrides disable annotation enforcement",
        ));
    }
    if truthy(settings.get("exclude")) || boolean(settings.get("exclude_gitignore")) == Some(true) {
        return Err(ConfigError::new(path, "mypy file exclusions need review"));
    }
    Ok(())
}
fn effective_settings(settings: &Settings, arguments: &[String]) -> Result<Settings, ConfigError> {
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
    for (name, values) in code_overrides(arguments, "disable-error-code enable-error-code")? {
        let key = name.replace('-', "_");
        let mut merged = codes(effective.get(&key));
        merged.extend(values);
        effective.insert(key, Value::Array(merged.into_iter().map(Value::String).collect()));
    }
    Ok(effective)
}
pub fn mypy_annotations(project: &Project, arguments: &[String]) -> Result<Option<String>, ConfigError> {
    if has_option(arguments, NON_GATING) {
        return Ok(Some("mypy is invoked without checking definitions".to_string()));
    }
    if has_option(arguments, UNSUPPORTED) {
        return Err(ConfigError::new(
            "Makefile",
            "mypy configuration or source overrides need review",
        ));
    }
    verify_source_scope(project, arguments, false)?;
    let (path, settings, overrides) = configuration(project)?;
    validate_configuration(&path, &settings, &overrides)?;
    let effective = effective_settings(&settings, arguments)?;
    let strict =
        arguments.iter().any(|argument| argument == "--strict") || boolean(settings.get("strict")) == Some(true);
    if disabled(&effective) || !(strict || boolean(effective.get("disallow_untyped_defs")) == Some(true)) {
        return Ok(Some(
            "mypy does not enforce untyped definitions (no-untyped-def)".to_string(),
        ));
    }
    Ok(None)
}
