//! TypeScript strictness probes and advisories.

use rustc_hash::FxHashSet;
use serde_json::Value;

use crate::project::repository::loading::Project;
use crate::project::repository::manifests::{array, nested_table};
use crate::project::repository::tools::Ecosystem;
use crate::project::strictness::strictness::{
    Arguments, Probe, Shortfall, StrictnessResult, UnverifiedConfigError, passes_strict_flag, read_json_config,
    resolve_local_relative, string_list,
};

const TYPESCRIPT_CONFIG: &str = "tsconfig.json";
const CONFIG_SUFFIXES: &[&str] = &["", ".json", "/tsconfig.json"];
const TYPESCRIPT_FIX: &str = "set \"strict\": true in compilerOptions";
const STRICT_SUBFLAGS: &[&str] = &[
    "noImplicitAny",
    "strictNullChecks",
    "strictFunctionTypes",
    "strictBindCallApply",
    "strictPropertyInitialization",
    "noImplicitThis",
    "useUnknownInCatchVariables",
    "alwaysStrict",
];
const UNCHECKED_INDEX_WARNING: &str = "TypeScript does not enable \"noUncheckedIndexedAccess\"; set \"noUncheckedIndexedAccess\": true in compilerOptions";
const VERBATIM_MODULE_WARNING: &str = "TypeScript explicitly disables \"verbatimModuleSyntax\"; remove \"verbatimModuleSyntax\": false or set it to true in compilerOptions";
const VITE_MODULE_WARNING: &str = "Vite TypeScript project explicitly disables both \"verbatimModuleSyntax\" and \"isolatedModules\"; enable \"verbatimModuleSyntax\": true in compilerOptions";
const ERASABLE_SYNTAX_WARNING: &str = "TypeScript explicitly disables \"erasableSyntaxOnly\"; remove \"erasableSyntaxOnly\": false or set it to true in compilerOptions";
const IMPLICIT_OVERRIDE_WARNING: &str = "TypeScript explicitly disables \"noImplicitOverride\"; remove \"noImplicitOverride\": false or set it to true in compilerOptions";
const EXPLICIT_FALSE_ADVISORIES: &[(&str, &str)] = &[
    ("erasableSyntaxOnly", ERASABLE_SYNTAX_WARNING),
    ("noImplicitOverride", IMPLICIT_OVERRIDE_WARNING),
];

fn local_extension(origin: &str, name: &str) -> Result<(), UnverifiedConfigError> {
    if name.starts_with("./") || name.starts_with("../") {
        Ok(())
    } else {
        Err(UnverifiedConfigError::new(
            origin,
            format!("{origin} extends {name}, which is not a local file"),
        ))
    }
}

/// Read a compiler option, following local `extends` chains.
pub fn compiler_option(
    project: &Project,
    path: &str,
    option: &str,
    visited: &FxHashSet<String>,
) -> Result<Option<bool>, UnverifiedConfigError> {
    if visited.contains(path) {
        return Err(UnverifiedConfigError::new(
            path,
            format!("the extends chain of {path} is circular"),
        ));
    }
    let document = read_json_config(project, path)?;
    if let Some(Value::Bool(value)) = nested_table(&document, "compilerOptions").get(option) {
        return Ok(Some(*value));
    }
    let mut bases: Vec<String> = string_list(&document, "extends");
    bases.reverse();
    let mut next_visited = visited.clone();
    next_visited.insert(path.to_string());
    for name in bases {
        local_extension(path, &name)?;
        let base = resolve_local_relative(project, path, &name, CONFIG_SUFFIXES)?;
        if let Some(setting) = compiler_option(project, &base, option, &next_visited)? {
            return Ok(Some(setting));
        }
    }
    Ok(None)
}

fn checked_configs(project: &Project) -> Result<Vec<String>, UnverifiedConfigError> {
    let document = read_json_config(project, TYPESCRIPT_CONFIG)?;
    let names: Vec<String> = array(&document, "references")
        .iter()
        .filter_map(Value::as_object)
        .filter_map(|reference| reference.get("path").and_then(Value::as_str))
        .map(str::to_string)
        .collect();
    let files_is_empty = document.get("files") == Some(&Value::Array(Vec::new()));
    if !files_is_empty || document.contains_key("include") || names.is_empty() {
        return Ok(vec![TYPESCRIPT_CONFIG.to_string()]);
    }
    names
        .iter()
        .map(|name| resolve_local_relative(project, TYPESCRIPT_CONFIG, name, CONFIG_SUFFIXES))
        .collect()
}

fn config_shortfall(project: &Project, path: &str) -> Result<Option<Shortfall>, UnverifiedConfigError> {
    if compiler_option(project, path, "strict", &FxHashSet::default())? != Some(true) {
        return Ok(Some(Shortfall::new(path, TYPESCRIPT_FIX)));
    }
    let mut disabled = Vec::new();
    for option in STRICT_SUBFLAGS {
        if compiler_option(project, path, option, &FxHashSet::default())? == Some(false) {
            disabled.push(*option);
        }
    }
    if !disabled.is_empty() {
        return Ok(Some(Shortfall::new(
            path,
            format!(
                "remove explicit false overrides on strict sub-flags ({}) in compilerOptions",
                disabled.join(", ")
            ),
        )));
    }
    Ok(None)
}

fn typescript_shortfall(project: &Project, calls: &Arguments) -> StrictnessResult {
    if passes_strict_flag(calls) || !project.entries.contains(TYPESCRIPT_CONFIG) {
        return Ok(None);
    }
    for path in checked_configs(project)? {
        if let Some(shortfall) = config_shortfall(project, &path)? {
            return Ok(Some(shortfall));
        }
    }
    Ok(None)
}

fn is_vite_project(project: &Project) -> bool {
    match project.root_manifest(Ecosystem::JavaScript) {
        Some(manifest) if manifest.dependencies.contains("vite") => true,
        _ => project.entries.iter().any(|entry| entry.starts_with("vite.config.")),
    }
}

fn safe_compiler_option(project: &Project, path: &str, option: &str) -> (Option<bool>, bool) {
    match compiler_option(project, path, option, &FxHashSet::default()) {
        Ok(value) => (value, true),
        Err(_) => (None, false),
    }
}

fn config_advisories(project: &Project, path: &str, vite: bool) -> Vec<(String, &'static str)> {
    let strict = safe_compiler_option(project, path, "strict").0;
    if strict != Some(true) {
        return Vec::new();
    }
    let mut advisories: Vec<(String, &'static str)> = Vec::new();
    let (unchecked, verified) = safe_compiler_option(project, path, "noUncheckedIndexedAccess");
    if verified && unchecked != Some(true) {
        advisories.push((path.to_string(), UNCHECKED_INDEX_WARNING));
    }
    let verbatim = safe_compiler_option(project, path, "verbatimModuleSyntax").0;
    let isolated = safe_compiler_option(project, path, "isolatedModules").0;
    if vite && verbatim == Some(false) && isolated == Some(false) {
        advisories.push((path.to_string(), VITE_MODULE_WARNING));
    } else if verbatim == Some(false) {
        advisories.push((path.to_string(), VERBATIM_MODULE_WARNING));
    }
    for (option, warning) in EXPLICIT_FALSE_ADVISORIES {
        if safe_compiler_option(project, path, option).0 == Some(false) {
            advisories.push((path.to_string(), warning));
        }
    }
    advisories
}

/// TypeScript configuration advisories that do not block the gate.
pub fn typescript_advisories(project: &Project) -> Vec<(String, &'static str)> {
    if !project.entries.contains(TYPESCRIPT_CONFIG) {
        return Vec::new();
    }
    let Ok(configs) = checked_configs(project) else {
        return Vec::new();
    };
    let vite = is_vite_project(project);
    configs
        .iter()
        .flat_map(|path| config_advisories(project, path, vite))
        .collect()
}

const TYPESCRIPT_PROBE: Probe = Probe {
    subject: "TypeScript",
    check: typescript_shortfall,
};

/// Probes for every TypeScript checker, in declaration order.
pub const TYPESCRIPT_PROBES: &[(&str, Probe)] = &[
    ("tsc", TYPESCRIPT_PROBE),
    ("vue-tsc", TYPESCRIPT_PROBE),
    ("tsgo", TYPESCRIPT_PROBE),
];
