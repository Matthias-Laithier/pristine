use std::collections::BTreeMap;

use serde_json::Value;

use super::{SAFE_FLAGS, VALUE_OPTIONS, scope_error};
use crate::project::repository::paths::{contains_word, normpath};
use crate::project::strictness::linting::shared::UnverifiedConfigError as ConfigError;

pub fn option_values(arguments: &[String], name: &str) -> Result<Vec<String>, ConfigError> {
    let mut values = Vec::new();
    let prefix = format!("{name}=");
    for (index, argument) in arguments.iter().enumerate() {
        if let Some(value) = argument.strip_prefix(&prefix) {
            values.push(value.to_string());
            continue;
        }
        if argument != name {
            continue;
        }
        match arguments.get(index + 1) {
            Some(following) if !following.starts_with("--") => values.push(following.clone()),
            _ => return Err(scope_error(format!("{name} has no statically readable value"))),
        }
    }
    Ok(values)
}
fn split_codes(value: &str) -> Vec<String> {
    value.split(',').map(|code| code.trim().to_string()).collect()
}
pub fn codes(value: Option<&Value>) -> Vec<String> {
    match value {
        Some(Value::String(value)) => split_codes(value),
        Some(Value::Array(values)) => values.iter().filter_map(Value::as_str).map(str::to_string).collect(),
        _ => Vec::new(),
    }
}
pub fn codes_of(values: &[String]) -> Vec<String> {
    values.iter().map(|value| value.trim().to_string()).collect()
}
pub fn has_option(arguments: &[String], names: &str) -> bool {
    arguments.iter().any(|argument| {
        let name = argument.split('=').next().unwrap_or(argument);
        contains_word(names, name)
    })
}
pub fn code_overrides(arguments: &[String], names: &str) -> Result<BTreeMap<String, Vec<String>>, ConfigError> {
    let mut overrides = BTreeMap::new();
    for name in names.split_whitespace() {
        let values = option_values(arguments, &format!("--{name}"))?;
        if values.is_empty() {
            continue;
        }
        overrides.insert(name.to_string(), split_codes(&values.join(",")));
    }
    Ok(overrides)
}
pub fn target_paths(arguments: &[String]) -> Result<Vec<String>, ConfigError> {
    let mut targets = Vec::new();
    let mut skip_value = false;
    for argument in arguments {
        if skip_value {
            skip_value = false;
            continue;
        }
        if !argument.starts_with('-') {
            targets.push(argument.clone());
            continue;
        }
        let option = argument.split('=').next().unwrap_or(argument);
        if !contains_word(VALUE_OPTIONS, option) && !contains_word(SAFE_FLAGS, option) {
            return Err(scope_error(format!(
                "annotation source scope for {option} needs review"
            )));
        }
        skip_value = contains_word(VALUE_OPTIONS, option) && !argument.contains('=');
    }
    if skip_value {
        return Err(scope_error("annotation command ends with an option missing its value"));
    }
    Ok(targets)
}
pub fn normalize_target(target: &str, absolute_root: &str) -> String {
    if target == absolute_root {
        return ".".to_string();
    }
    normpath(target.strip_prefix(&format!("{absolute_root}/")).unwrap_or(target))
}
