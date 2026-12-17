//! Python strictness probes: mypy, pyright, basedpyright and ty.

use serde_json::{Map, Value};

use crate::project::repository::loading::Project;
use crate::project::repository::manifests::{nested_table, table};
use crate::project::repository::tools::Ecosystem;
use crate::project::strictness::ini::Ini;
use crate::project::strictness::strictness::{
    Arguments, Probe, Shortfall, StrictnessResult, UnverifiedConfigError, passes_strict_flag, read_json_config,
};

const MYPY: &str = "mypy";
const MYPY_INI_FILES: &[&str] = &["mypy.ini", ".mypy.ini"];
const SETUP_CFG: &str = "setup.cfg";
const MYPY_FIX: &str = "set strict = true in its configuration or pass --strict in make check";
const PYRIGHT_CONFIG: &str = "pyrightconfig.json";
const MODE_KEY: &str = "typeCheckingMode";
const PYRIGHT_FIX: &str = "set typeCheckingMode to \"strict\"";
const PYRIGHT_CRITICAL_RULES: &[&str] = &[
    "reportGeneralTypeIssues",
    "reportMissingImports",
    "reportOptionalMemberAccess",
    "reportOptionalSubscript",
];
const TY_CRITICAL_RULES: &[&str] = &[
    "unresolved-reference",
    "invalid-assignment",
    "invalid-return-type",
    "invalid-argument-type",
];
const BROAD_EXCLUDES: &[&str] = &["*", "**", "src", "src/*", "src/**", "app", "app/*", "app/**"];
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

struct PyrightFlavor {
    sections: &'static [&'static str],
    strict_modes: &'static [&'static str],
    default_is_strict: bool,
}

const PYRIGHT: PyrightFlavor = PyrightFlavor {
    sections: &["pyright"],
    strict_modes: &["strict"],
    default_is_strict: false,
};
const BASEDPYRIGHT: PyrightFlavor = PyrightFlavor {
    sections: &["basedpyright", "pyright"],
    strict_modes: &["strict", "recommended", "all"],
    default_is_strict: true,
};

/// Boolean reading used for INI and TOML settings.
pub fn boolean(value: Option<&Value>) -> Option<bool> {
    match value {
        Some(Value::Bool(value)) => Some(*value),
        Some(Value::String(value)) => BOOLEAN_STATES
            .iter()
            .find(|(text, _)| *text == value.to_lowercase())
            .map(|(_, state)| *state),
        _ => None,
    }
}

/// Boolean reading for raw INI strings.
pub fn boolean_text(value: Option<&str>) -> Option<bool> {
    value.and_then(|text| {
        BOOLEAN_STATES
            .iter()
            .find(|(state, _)| *state == text.to_lowercase())
            .map(|(_, state)| *state)
    })
}

/// Parse and cache a mypy INI file.
pub fn parse_mypy_ini(project: &Project, path: &str) -> Result<std::rc::Rc<Ini>, UnverifiedConfigError> {
    if let Some(cached) = project.ini_cache.borrow().get(path) {
        return Ok(cached.clone());
    }
    let Some(text) = project.reader.text(path) else {
        return Err(UnverifiedConfigError::new(path, format!("{path} is unreadable")));
    };
    let parser = Ini::parse(&text)
        .map_err(|error| UnverifiedConfigError::new(path, format!("{path} cannot be parsed ({error})")))?;
    let parser = std::rc::Rc::new(parser);
    project.ini_cache.borrow_mut().insert(path.to_string(), parser.clone());
    Ok(parser)
}

fn ini_strict(project: &Project, path: &str) -> Result<Option<bool>, UnverifiedConfigError> {
    let parser = parse_mypy_ini(project, path)?;
    if !parser.has_section(MYPY) {
        return Ok(None);
    }
    let section = parser.section(MYPY);
    Ok(Some(
        boolean_text(section.get("strict").map(String::as_str)).unwrap_or(false),
    ))
}

/// Configured mypy path and whether it enables strict checking.
pub fn mypy_configuration(project: &Project) -> Result<(String, bool), UnverifiedConfigError> {
    if let Some(ini_file) = MYPY_INI_FILES.iter().find(|name| project.entries.contains(**name)) {
        let strict = ini_strict(project, ini_file)?.unwrap_or(false);
        return Ok(((*ini_file).to_string(), strict));
    }
    let manifest = project.root_manifest(Ecosystem::Python);
    if let Some(manifest) = manifest {
        if manifest.settings.contains_key(MYPY) {
            let strict = table(&manifest.settings, MYPY).get("strict") == Some(&Value::Bool(true));
            return Ok((manifest.path.clone(), strict));
        }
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

fn mypy_shortfall(project: &Project, calls: &Arguments) -> StrictnessResult {
    if passes_strict_flag(calls) {
        return Ok(None);
    }
    let (path, strict) = mypy_configuration(project)?;
    if strict {
        Ok(None)
    } else {
        Ok(Some(Shortfall::new(path, MYPY_FIX)))
    }
}

fn pyright_section(
    project: &Project,
    flavor: &PyrightFlavor,
) -> Result<(String, Map<String, Value>), UnverifiedConfigError> {
    if project.entries.contains(PYRIGHT_CONFIG) {
        return Ok((PYRIGHT_CONFIG.to_string(), read_json_config(project, PYRIGHT_CONFIG)?));
    }
    let manifest = project.root_manifest(Ecosystem::Python);
    let settings = manifest.map(|manifest| manifest.settings.clone()).unwrap_or_default();
    let section = flavor
        .sections
        .iter()
        .find(|name| settings.contains_key(**name))
        .map(|name| nested_table(&settings, name))
        .unwrap_or_default();
    Ok((
        manifest.map_or_else(|| PYRIGHT_CONFIG.to_string(), |manifest| manifest.path.clone()),
        section,
    ))
}

fn has_broad_exclude(section: &Map<String, Value>) -> bool {
    match section.get("exclude") {
        Some(Value::Array(patterns)) => patterns.iter().any(|pattern| {
            pattern
                .as_str()
                .is_some_and(|text| BROAD_EXCLUDES.contains(&text.trim().trim_end_matches('/')))
        }),
        _ => false,
    }
}

fn pyright_shortfall(project: &Project, flavor: &PyrightFlavor) -> StrictnessResult {
    let (path, section) = pyright_section(project, flavor)?;
    let mode = section.get(MODE_KEY);
    let strict = match mode {
        None => flavor.default_is_strict,
        Some(Value::String(value)) => flavor.strict_modes.contains(&value.as_str()),
        Some(_) => false,
    };
    if !strict {
        return Ok(Some(Shortfall::new(path, PYRIGHT_FIX)));
    }
    let disabled: Vec<&str> = PYRIGHT_CRITICAL_RULES
        .iter()
        .copied()
        .filter(|rule| {
            section
                .get(*rule)
                .is_some_and(|value| matches!(value, Value::Bool(false)) || value.as_str() == Some("none"))
        })
        .collect();
    if !disabled.is_empty() {
        return Ok(Some(Shortfall::new(
            path,
            format!("do not disable critical Pyright rules ({})", disabled.join(", ")),
        )));
    }
    if has_broad_exclude(&section) {
        return Ok(Some(Shortfall::new(
            path,
            "do not exclude source directories from Pyright type checking",
        )));
    }
    Ok(None)
}

fn pyright_probe(project: &Project, _: &Arguments) -> StrictnessResult {
    pyright_shortfall(project, &PYRIGHT)
}

fn basedpyright_probe(project: &Project, _: &Arguments) -> StrictnessResult {
    pyright_shortfall(project, &BASEDPYRIGHT)
}

fn ty_shortfall(project: &Project, _: &Arguments) -> StrictnessResult {
    let Some(manifest) = project.root_manifest(Ecosystem::Python) else {
        return Ok(None);
    };
    let ty_table = table(&manifest.settings, "ty");
    let rules = table(&ty_table, "rules");
    let disabled: Vec<&str> = TY_CRITICAL_RULES
        .iter()
        .copied()
        .filter(|rule| rules.get(*rule).and_then(Value::as_str) == Some("ignore"))
        .collect();
    if !disabled.is_empty() {
        return Ok(Some(Shortfall::new(
            manifest.path.clone(),
            format!("do not set critical ty rules ({}) to 'ignore'", disabled.join(", ")),
        )));
    }
    let source_table = table(&ty_table, "src");
    if has_broad_exclude(&source_table) {
        return Ok(Some(Shortfall::new(
            manifest.path.clone(),
            "do not exclude source directories in [tool.ty.src]",
        )));
    }
    Ok(None)
}

/// Probes in Python strictness order.
pub const PYTHON_PROBES: &[(&str, Probe)] = &[
    (
        "mypy",
        Probe {
            subject: "mypy",
            check: mypy_shortfall,
        },
    ),
    (
        "pyright",
        Probe {
            subject: "pyright",
            check: pyright_probe,
        },
    ),
    (
        "basedpyright",
        Probe {
            subject: "basedpyright",
            check: basedpyright_probe,
        },
    ),
    (
        "ty",
        Probe {
            subject: "ty",
            check: ty_shortfall,
        },
    ),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boolean_values_match_configparser_states() {
        assert_eq!(boolean_text(Some("True")), Some(true));
        assert_eq!(boolean_text(Some("off")), Some(false));
        assert_eq!(boolean_text(Some("maybe")), None);
        assert_eq!(boolean(Some(&Value::Bool(true))), Some(true));
        assert_eq!(boolean(Some(&Value::String("YES".to_string()))), Some(true));
    }
}
