use std::rc::Rc;

use serde_json::Value;

use crate::project::commands::shell::ini::Ini;
use crate::project::repository::loading::Project;
use crate::project::repository::manifests::table;
use crate::project::repository::tools::Ecosystem;
use crate::project::strictness::linting::shared::UnverifiedConfigError as ConfigError;

mod probes;

pub use probes::PYTHON_PROBES;

const MYPY: &str = "mypy";
const MYPY_INI_FILES: &[&str] = &["mypy.ini", ".mypy.ini"];
const SETUP_CFG: &str = "setup.cfg";
const BOOLEAN_STATES: &[(&str, bool)] = &[
    ("1", true),
    ("yes", true),
    ("true", true),
    ("on", true),
    ("0", false),
    ("no", false),
    ("false", false),
    ("off", false),
];
fn boolean_state(text: &str) -> Option<bool> {
    BOOLEAN_STATES
        .iter()
        .find(|(state, _)| *state == text.to_lowercase())
        .map(|(_, state)| *state)
}
pub fn boolean(value: Option<&Value>) -> Option<bool> {
    match value {
        Some(Value::Bool(value)) => Some(*value),
        Some(Value::String(value)) => boolean_state(value),
        _ => None,
    }
}
pub fn boolean_text(value: Option<&str>) -> Option<bool> {
    value.and_then(boolean_state)
}
pub fn parse_mypy_ini(project: &Project, path: &str) -> Result<Rc<Ini>, ConfigError> {
    if let Some(cached) = project.ini_cache.borrow().get(path) {
        return Ok(cached.clone());
    }
    let Some(text) = project.reader.text(path) else {
        return Err(ConfigError::new(path, format!("{path} is unreadable")));
    };
    let parser =
        Ini::parse(&text).map_err(|error| ConfigError::new(path, format!("{path} cannot be parsed ({error})")))?;
    let parser = Rc::new(parser);
    project.ini_cache.borrow_mut().insert(path.to_string(), parser.clone());
    Ok(parser)
}
fn ini_strict(project: &Project, path: &str) -> Result<Option<bool>, ConfigError> {
    let parser = parse_mypy_ini(project, path)?;
    if !parser.has_section(MYPY) {
        return Ok(None);
    }
    let section = parser.section(MYPY);
    Ok(Some(
        boolean_text(section.get("strict").map(String::as_str)).unwrap_or(false),
    ))
}
pub fn mypy_configuration(project: &Project) -> Result<(String, bool), ConfigError> {
    if let Some(ini_file) = MYPY_INI_FILES.iter().find(|name| project.entries.contains(**name)) {
        let strict = ini_strict(project, ini_file)?.unwrap_or(false);
        return Ok(((*ini_file).to_string(), strict));
    }
    let manifest = project.root_manifest(Ecosystem::Python);
    if let Some(manifest) = manifest.filter(|manifest| manifest.settings.contains_key(MYPY)) {
        let strict = table(&manifest.settings, MYPY).get("strict") == Some(&Value::Bool(true));
        return Ok((manifest.path.clone(), strict));
    }
    if project.entries.contains(SETUP_CFG) {
        if let Some(strict) = ini_strict(project, SETUP_CFG)? {
            return Ok((SETUP_CFG.to_string(), strict));
        }
    }
    Ok((
        manifest.map_or_else(|| SETUP_CFG.to_string(), |manifest| manifest.path.clone()),
        false,
    ))
}
#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::{boolean, boolean_text};

    #[test]
    fn boolean_values_match_configparser_states() {
        assert_eq!(boolean_text(Some("True")), Some(true));
        assert_eq!(boolean_text(Some("off")), Some(false));
        assert_eq!(boolean_text(Some("maybe")), None);
        assert_eq!(boolean(Some(&Value::Bool(true))), Some(true));
        assert_eq!(boolean(Some(&Value::String("YES".to_string()))), Some(true));
    }
}
