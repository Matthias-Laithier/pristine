use serde_json::{Map, Value};

use crate::project::repository::loading::Project;
use crate::project::repository::manifests::{array, table};
use crate::project::repository::paths::{basename, dirname};
use crate::project::strictness::annotations::scope::{
    excluded_python_sources, gitignore_patterns, has_option, python_sources,
};
use crate::project::strictness::linting::shared::UnverifiedConfigError as ConfigError;

const UNSUPPORTED: &str = "--config --per-file-ignores --extend-per-file-ignores --extension";
const EXCLUDES: &str = "--exclude --extend-exclude";
const NESTED_CONFIG_NAMES: &[&str] = &["ruff.toml", ".ruff.toml", "pyproject.toml"];
fn verify_exclusions(path: &str, settings: &Map<String, Value>, arguments: &[String]) -> Result<(), ConfigError> {
    if has_option(arguments, UNSUPPORTED) {
        return Err(ConfigError::new(
            "Makefile",
            "Ruff configuration overrides are not statically supported",
        ));
    }
    if has_option(arguments, EXCLUDES)
        || !array(settings, "exclude").is_empty()
        || !array(settings, "extend-exclude").is_empty()
    {
        return Err(ConfigError::new(path, "Ruff file exclusions need review"));
    }
    if !array(&table(settings, "lint"), "exclude").is_empty() {
        return Err(ConfigError::new(path, "Ruff lint exclusions need review"));
    }
    Ok(())
}
fn nested_configs(project: &Project) -> Vec<&String> {
    project
        .files
        .iter()
        .filter(|name| name.contains('/') && NESTED_CONFIG_NAMES.contains(&basename(name)))
        .collect()
}
pub(super) fn scoped_settings(
    project: &Project,
    path: &str,
    settings: &Map<String, Value>,
    arguments: &[String],
) -> Result<(), ConfigError> {
    verify_exclusions(path, settings, arguments)?;
    if arguments.iter().any(|argument| argument == "--isolated") {
        return Ok(());
    }
    let nested = nested_configs(project);
    if nested.is_empty() {
        return Ok(());
    }
    let joined = nested.iter().map(|path| path.as_str()).collect::<Vec<_>>().join(", ");
    Err(ConfigError::new(
        path,
        format!("nested Python configuration needs review: {joined}"),
    ))
}
fn gitignore_paths(project: &Project) -> Vec<&String> {
    project
        .files
        .iter()
        .filter(|path| basename(path) == ".gitignore")
        .collect()
}
fn verify_ignore_file(project: &Project, ignore_path: &str, sources: &[&String]) -> Result<(), ConfigError> {
    let Some(text) = project.reader.text(ignore_path) else {
        return Err(ConfigError::new(ignore_path, "Git ignore rules are unreadable"));
    };
    let prefix = match dirname(ignore_path) {
        "" => String::new(),
        parent => format!("{parent}/"),
    };
    let relative: Vec<String> = sources
        .iter()
        .filter_map(|source| source.strip_prefix(&prefix).map(str::to_string))
        .collect();
    if !relative.is_empty() && excluded_python_sources(&relative, &gitignore_patterns(&text)) {
        return Err(ConfigError::new(
            ignore_path,
            "Git ignore rules may exclude discovered Python source from Ruff",
        ));
    }
    Ok(())
}
pub(super) fn verify_gitignore_scope(
    project: &Project,
    arguments: &[String],
    settings: &Map<String, Value>,
) -> Result<(), ConfigError> {
    if arguments.iter().any(|argument| argument == "--no-respect-gitignore")
        || settings.get("respect-gitignore") == Some(&Value::Bool(false))
    {
        return Ok(());
    }
    let sources = python_sources(project);
    for ignore_path in gitignore_paths(project) {
        verify_ignore_file(project, ignore_path, &sources)?;
    }
    Ok(())
}
