//! ESLint rule-set configuration checks.

use serde_json::{Map, Value};

use crate::project::automation::{CHECK_ID, is_configured, is_typescript};
use crate::project::repository::loading::Project;
use crate::project::repository::manifests::table;
use crate::project::repository::tools::tool;
use crate::project::strictness::linting::eslint_configurations::{
    PACKAGE_CONFIG, SUPPORTED_FLAT_CONFIGS, package_config, resolve_config,
};
use crate::project::strictness::linting::eslint_flat::parser::parse_flat_config;
use crate::project::strictness::strictness::{
    UnverifiedConfigError, read_json_config, string_list, unverified_finding,
};
use crate::reports::findings::{Finding, Severity};

const STRICT_PRESET_NAME: &str = "@typescript-eslint/strict-type-checked";
const STRICT_PRESETS: &[&str] = &[
    "@typescript-eslint/strict-type-checked",
    "plugin:@typescript-eslint/strict-type-checked",
];
const REACT_HOOKS_PRESET: &[&str] = &["plugin:react-hooks/recommended"];
const JSX_A11Y_PRESETS: &[&str] = &["plugin:jsx-a11y/recommended", "plugin:jsx-a11y/strict"];
const REACT_HOOKS_RULES: &[&str] = &["react-hooks/rules-of-hooks", "react-hooks/exhaustive-deps"];
const JSX_A11Y_RULE: &str = "jsx-a11y/alt-text";
const CORE_PRESET_RULES: &[&str] = &[
    "@typescript-eslint/no-floating-promises",
    "@typescript-eslint/no-explicit-any",
];
const BASE_PRESET_RULES: &[&str] = &[
    "@typescript-eslint/no-floating-promises",
    "@typescript-eslint/no-explicit-any",
    "@typescript-eslint/no-misused-promises",
];
const REQUIRED_EXPLICIT_RULES: &[&str] = &["@typescript-eslint/switch-exhaustiveness-check"];
const ESLINT_FIX: &str = "enable @typescript-eslint/strict-type-checked, no-floating-promises, no-explicit-any, no-misused-promises, and switch-exhaustiveness-check (plus react-hooks and jsx-a11y in React projects)";
const UNUSED_DISABLE_WARNING: &str = "ESLint explicitly disables \"reportUnusedDisableDirectives\"; remove the override or set it to \"warn\" or \"error\"";
const DIRECTIVE_OPTION: &str = "reportUnusedDisableDirectives";
const UNPROVED_PRESET: &str = "the explicit rules do not prove the @typescript-eslint/strict-type-checked preset";
const UNKNOWN_EXTENDS: &str = "the extends configuration does not include a supported strict preset";
const UNVERIFIED_PREFIX: &str = "cannot verify that the ESLint rule sets are configured:";

fn eslint_configured(project: &Project) -> bool {
    let eslint = tool("eslint").expect("eslint tool");
    let Some(manifest) = project.root_manifest(eslint.ecosystem) else {
        return false;
    };
    let entries: rustc_hash::FxHashSet<String> = project.entries.iter().cloned().collect();
    is_typescript(project, project.manifests(eslint.ecosystem))
        && is_configured(eslint, std::slice::from_ref(manifest), &entries)
}

/// True when an ESLint severities value enables the rule.
pub fn rule_enabled(severity: &Value) -> bool {
    let level = match severity {
        Value::Array(values) if !values.is_empty() => &values[0],
        other => other,
    };
    match level {
        Value::String(value) => value == "error" || value == "warn",
        Value::Number(value) => value.as_u64() == Some(1) || value.as_u64() == Some(2),
        _ => false,
    }
}

fn has_preset(extends: &[String], presets: &[&str]) -> bool {
    extends.iter().any(|value| presets.contains(&value.as_str()))
}

/// True when the project declares React as a runtime dependency.
pub fn react_declared(project: &Project) -> bool {
    let eslint = tool("eslint").expect("eslint tool");
    project
        .root_manifest(eslint.ecosystem)
        .is_some_and(|manifest| manifest.dependencies.contains("react") || manifest.dependencies.contains("react-dom"))
}

fn base_shortfall(extends: &[String], rules: &Map<String, Value>) -> (Vec<String>, &'static str) {
    if has_preset(extends, STRICT_PRESETS) {
        let mut missing: Vec<String> = BASE_PRESET_RULES
            .iter()
            .filter(|rule| rules.get(**rule).is_some_and(|severity| !rule_enabled(severity)))
            .map(|rule| (*rule).to_string())
            .collect();
        missing.extend(
            REQUIRED_EXPLICIT_RULES
                .iter()
                .filter(|rule| rules.get(**rule).is_none_or(|severity| !rule_enabled(severity)))
                .map(|rule| (*rule).to_string()),
        );
        return (missing, "");
    }
    if !extends.is_empty() {
        return (Vec::new(), UNKNOWN_EXTENDS);
    }
    if CORE_PRESET_RULES
        .iter()
        .all(|rule| rules.get(*rule).is_some_and(rule_enabled))
    {
        return (Vec::new(), UNPROVED_PRESET);
    }
    (vec![STRICT_PRESET_NAME.to_string()], "")
}

fn is_disabled_directive(value: Option<&Value>) -> bool {
    match value {
        Some(Value::Bool(value)) => !*value,
        Some(Value::String(value)) => value == "off",
        Some(Value::Number(value)) => value.as_u64() == Some(0),
        _ => false,
    }
}

fn unused_disable_findings(project: &Project, path: &str, document: &Map<String, Value>) -> Vec<Finding> {
    let linter_options = table(document, "linterOptions");
    let disabled = is_disabled_directive(document.get(DIRECTIVE_OPTION))
        || is_disabled_directive(linter_options.get(DIRECTIVE_OPTION));
    if !disabled {
        return Vec::new();
    }
    vec![Finding::code(
        project.shown(path),
        1,
        CHECK_ID,
        Severity::Warning,
        UNUSED_DISABLE_WARNING,
    )]
}

fn react_shortfall(project: &Project, extends: &[String], rules: &Map<String, Value>) -> Vec<String> {
    if !react_declared(project) {
        return Vec::new();
    }
    let mut missing = Vec::new();
    let hooks_disabled = REACT_HOOKS_RULES
        .iter()
        .any(|rule| rules.get(*rule).is_some_and(|severity| !rule_enabled(severity)));
    if !has_preset(extends, REACT_HOOKS_PRESET) || hooks_disabled {
        missing.push("react-hooks".to_string());
    }
    let a11y_disabled = rules.get(JSX_A11Y_RULE).is_some_and(|severity| !rule_enabled(severity));
    if !has_preset(extends, JSX_A11Y_PRESETS) || a11y_disabled {
        missing.push("jsx-a11y".to_string());
    }
    missing
}

fn load_eslint_document(project: &Project, path: &str) -> Result<Map<String, Value>, UnverifiedConfigError> {
    if path == PACKAGE_CONFIG {
        let eslint = tool("eslint").expect("eslint tool");
        return package_config(project.root_manifest(eslint.ecosystem));
    }
    if SUPPORTED_FLAT_CONFIGS.contains(&path) {
        return parse_flat_config(project, path);
    }
    read_json_config(project, path)
}

/// ESLint rule-set findings for a configured TypeScript project.
pub fn eslint_shortfall(project: &Project) -> Vec<Finding> {
    if !eslint_configured(project) {
        return Vec::new();
    }
    let eslint = tool("eslint").expect("eslint tool");
    let (path, limitation) = resolve_config(project, project.manifests(eslint.ecosystem));
    if let Some(limitation) = limitation {
        return vec![unverified_finding(
            project,
            &path,
            format!("{UNVERIFIED_PREFIX} {path} {limitation}"),
        )];
    }
    let document = match load_eslint_document(project, &path) {
        Ok(document) => document,
        Err(error) => {
            return vec![unverified_finding(
                project,
                &error.path,
                format!("{UNVERIFIED_PREFIX} {}", error.reason),
            )];
        }
    };
    let extends = string_list(&document, "extends");
    let rules = table(&document, "rules");
    let (mut missing, reason) = base_shortfall(&extends, &rules);
    if reason.is_empty() {
        missing.extend(react_shortfall(project, &extends, &rules));
    }
    let findings = unused_disable_findings(project, &path, &document);
    if missing.is_empty() && !reason.is_empty() {
        let mut result = vec![unverified_finding(
            project,
            &path,
            format!("{UNVERIFIED_PREFIX} {reason}"),
        )];
        result.extend(findings);
        return result;
    }
    if missing.is_empty() {
        return findings;
    }
    let mut result = vec![Finding::code(
        project.shown(&path),
        1,
        CHECK_ID,
        Severity::Error,
        format!(
            "ESLint does not enable the required rule sets ({}); {ESLINT_FIX}",
            missing.join(", ")
        ),
    )];
    result.extend(findings);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn severities_follow_eslint_semantics() {
        assert!(rule_enabled(&Value::from("error")));
        assert!(rule_enabled(&Value::from("warn")));
        assert!(rule_enabled(&Value::from(2)));
        assert!(!rule_enabled(&Value::from("off")));
        assert!(!rule_enabled(&Value::from(0)));
        assert!(!rule_enabled(&Value::Bool(true)));
        assert!(rule_enabled(&serde_json::json!(["error", {"fix": true}])));
        assert!(!rule_enabled(&serde_json::json!([0, {"fix": true}])));
        assert!(!rule_enabled(&Value::Array(Vec::new())));
    }
}
