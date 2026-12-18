use serde_json::{Map, Value};

use crate::project::repository::loading::Project;
use crate::project::repository::manifests::{nested_table, table};
use crate::project::repository::tools::Ecosystem;
use crate::project::strictness::linting::shared::{
    Arguments, Probe, Shortfall, StrictnessResult, UnverifiedConfigError as ConfigError, passes_strict_flag,
    read_json_config,
};
use crate::project::strictness::python_strictness::mypy_configuration;

const MYPY_FIX: &str = "set strict = true in its configuration or pass --strict in make check";
const TY_CRITICAL_RULES: &str = "unresolved-reference invalid-assignment invalid-return-type invalid-argument-type";
const PYRIGHT_CONFIG: &str = "pyrightconfig.json";
const MODE_KEY: &str = "typeCheckingMode";
const PYRIGHT_FIX: &str = "set typeCheckingMode to \"strict\"";
const PYRIGHT_CRITICAL_RULES: &str =
    "reportGeneralTypeIssues reportMissingImports reportOptionalMemberAccess reportOptionalSubscript";
const BROAD_EXCLUDES: &[&str] = &["*", "**", "src", "src/*", "src/**", "app", "app/*", "app/**"];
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

pub const PYTHON_PROBES: &[(&str, Probe)] = &[
    ("mypy", probe("mypy", mypy_shortfall)),
    ("pyright", probe("pyright", pyright_probe)),
    ("basedpyright", probe("basedpyright", basedpyright_probe)),
    ("ty", probe("ty", ty_shortfall)),
];
const fn probe(subject: &'static str, check: fn(&Project, &Arguments) -> StrictnessResult) -> Probe {
    Probe { subject, check }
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
fn ty_shortfall(project: &Project, _: &Arguments) -> StrictnessResult {
    let Some(manifest) = project.root_manifest(Ecosystem::Python) else {
        return Ok(None);
    };
    let ty_table = table(&manifest.settings, "ty");
    let rules = table(&ty_table, "rules");
    let disabled: Vec<&str> = TY_CRITICAL_RULES
        .split_whitespace()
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
struct PyrightFlavor {
    sections: &'static [&'static str],
    strict_modes: &'static [&'static str],
    default_is_strict: bool,
}
fn pyright_section(project: &Project, flavor: &PyrightFlavor) -> Result<(String, Map<String, Value>), ConfigError> {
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
fn broad_pattern(value: &Value) -> bool {
    value
        .as_str()
        .is_some_and(|text| BROAD_EXCLUDES.contains(&text.trim().trim_end_matches('/')))
}
fn has_broad_exclude(section: &Map<String, Value>) -> bool {
    match section.get("exclude") {
        Some(Value::Array(patterns)) => patterns.iter().any(broad_pattern),
        _ => false,
    }
}
fn strict_mode(section: &Map<String, Value>, flavor: &PyrightFlavor) -> bool {
    match section.get(MODE_KEY) {
        None => flavor.default_is_strict,
        Some(Value::String(value)) => flavor.strict_modes.contains(&value.as_str()),
        Some(_) => false,
    }
}
fn disabled_critical_rules(section: &Map<String, Value>) -> Vec<&str> {
    PYRIGHT_CRITICAL_RULES
        .split_whitespace()
        .filter(|rule| {
            section
                .get(*rule)
                .is_some_and(|value| matches!(value, Value::Bool(false)) || value.as_str() == Some("none"))
        })
        .collect()
}
fn pyright_shortfall(project: &Project, flavor: &PyrightFlavor) -> StrictnessResult {
    let (path, section) = pyright_section(project, flavor)?;
    if !strict_mode(&section, flavor) {
        return Ok(Some(Shortfall::new(path, PYRIGHT_FIX)));
    }
    let disabled = disabled_critical_rules(&section);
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
