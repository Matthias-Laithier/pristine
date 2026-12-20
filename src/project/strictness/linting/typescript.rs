use serde_json::{Map, Value};

use crate::project::automation::CHECK_ID;
use crate::project::repository::loading::Project;
use crate::project::repository::manifests::table;
use crate::project::repository::tools::Ecosystem;
use crate::project::strictness::linting::eslint_flat::eslint_configurations::{
    PACKAGE_CONFIG, SUPPORTED_FLAT_CONFIGS, package_config, resolve_config,
};
use crate::project::strictness::linting::eslint_flat::parser::parse_flat_config;
use crate::project::strictness::linting::shared::{
    UnverifiedConfigError as ConfigError, read_json_config, string_list, unverified_finding,
};
use crate::reports::findings::{Finding, Severity};

const ESLINT_FIX: &str = "enable @typescript-eslint/strict-type-checked, no-floating-promises, no-explicit-any, no-misused-promises, and switch-exhaustiveness-check (plus react-hooks and jsx-a11y in React projects)";
const UNUSED_DISABLE_WARNING: &str = "ESLint explicitly disables \"reportUnusedDisableDirectives\"; remove the override or set it to \"warn\" or \"error\"";
const STRICT_PRESETS: &[&str] = &[
    "@typescript-eslint/strict-type-checked",
    "plugin:@typescript-eslint/strict-type-checked",
];
const REACT_HOOKS_PRESET: &[&str] = &["plugin:react-hooks/recommended"];
const JSX_A11Y_PRESETS: &[&str] = &["plugin:jsx-a11y/recommended", "plugin:jsx-a11y/strict"];
const REACT_HOOKS_RULES: &[&str] = &["react-hooks/rules-of-hooks", "react-hooks/exhaustive-deps"];
const JSX_A11Y_RULE: &str = "jsx-a11y/alt-text";
const BASE_PRESET_RULES: &[&str] = &[
    "@typescript-eslint/no-floating-promises",
    "@typescript-eslint/no-explicit-any",
    "@typescript-eslint/no-misused-promises",
];
const REQUIRED_EXPLICIT_RULES: &[&str] = &["@typescript-eslint/switch-exhaustiveness-check"];
const UNPROVED_PRESET: &str = "the explicit rules do not prove the @typescript-eslint/strict-type-checked preset";
const UNKNOWN_EXTENDS: &str = "the extends configuration does not include a supported strict preset";
type Settings = Map<String, Value>;
fn load(project: &Project, path: &str) -> Result<Settings, ConfigError> {
    match path {
        PACKAGE_CONFIG => package_config(project.root_manifest(Ecosystem::JavaScript)),
        path if SUPPORTED_FLAT_CONFIGS.contains(&path) => parse_flat_config(project, path),
        _ => read_json_config(project, path),
    }
}
fn unverified_eslint(project: &Project, path: &str, detail: &str) -> Vec<Finding> {
    vec![unverified_finding(
        project,
        path,
        format!("cannot verify that the ESLint rule sets are configured: {detail}"),
    )]
}
fn finding(project: &Project, path: &str, severity: Severity, message: impl Into<String>) -> Finding {
    Finding::code(project.shown(path), 1, CHECK_ID, severity, message)
}
fn is_disabled_directive(value: Option<&Value>) -> bool {
    match value {
        Some(Value::Bool(value)) => !*value,
        Some(Value::String(value)) => value == "off",
        Some(Value::Number(value)) => value.as_u64() == Some(0),
        _ => false,
    }
}
fn unused_disable_findings(project: &Project, path: &str, document: &Settings) -> Vec<Finding> {
    let linter_options = table(document, "linterOptions");
    let disabled = is_disabled_directive(document.get("reportUnusedDisableDirectives"))
        || is_disabled_directive(linter_options.get("reportUnusedDisableDirectives"));
    disabled
        .then(|| finding(project, path, Severity::Warning, UNUSED_DISABLE_WARNING))
        .into_iter()
        .collect()
}
fn build_findings(
    project: &Project,
    path: &str,
    missing: Vec<String>,
    reason: &str,
    findings: Vec<Finding>,
) -> Vec<Finding> {
    if !missing.is_empty() {
        let mut result = vec![finding(
            project,
            path,
            Severity::Error,
            format!(
                "ESLint does not enable the required rule sets ({}); {ESLINT_FIX}",
                missing.join(", ")
            ),
        )];
        result.extend(findings);
        return result;
    }
    if !reason.is_empty() {
        let mut result = unverified_eslint(project, path, reason);
        result.extend(findings);
        return result;
    }
    findings
}
fn evaluated_findings(project: &Project, path: &str, document: &Settings) -> Vec<Finding> {
    let extends = string_list(document, "extends");
    let rules = table(document, "rules");
    let (mut missing, reason) = base_shortfall(&extends, &rules);
    if reason.is_empty() {
        missing.extend(react_shortfall(project, &extends, &rules));
    }
    let findings = unused_disable_findings(project, path, document);
    build_findings(project, path, missing, reason, findings)
}
pub fn eslint_shortfall(project: &Project) -> Vec<Finding> {
    if !super::typescript_configured(project, "eslint") {
        return Vec::new();
    }
    let (path, limitation) = resolve_config(project, project.manifests(Ecosystem::JavaScript));
    if let Some(limitation) = limitation {
        return unverified_eslint(project, &path, &format!("{path} {limitation}"));
    }
    let document = match load(project, &path) {
        Ok(document) => document,
        Err(error) => return unverified_eslint(project, &error.path, &error.reason),
    };
    evaluated_findings(project, &path, &document)
}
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
pub fn react_declared(project: &Project) -> bool {
    project
        .root_manifest(Ecosystem::JavaScript)
        .is_some_and(|manifest| manifest.dependencies.contains("react") || manifest.dependencies.contains("react-dom"))
}
fn rule_shortfall(rules: &Map<String, Value>, names: &[&str], required: bool) -> Vec<String> {
    names
        .iter()
        .filter(|rule| match rules.get(**rule) {
            Some(severity) => !rule_enabled(severity),
            None => required,
        })
        .map(|rule| (*rule).to_string())
        .collect()
}
fn base_shortfall(extends: &[String], rules: &Map<String, Value>) -> (Vec<String>, &'static str) {
    if has_preset(extends, STRICT_PRESETS) {
        let mut missing = rule_shortfall(rules, BASE_PRESET_RULES, false);
        missing.extend(rule_shortfall(rules, REQUIRED_EXPLICIT_RULES, true));
        return (missing, "");
    }
    if !extends.is_empty() {
        return (Vec::new(), UNKNOWN_EXTENDS);
    }
    if BASE_PRESET_RULES[..2]
        .iter()
        .all(|rule| rules.get(*rule).is_some_and(rule_enabled))
    {
        return (Vec::new(), UNPROVED_PRESET);
    }
    (vec![STRICT_PRESETS[0].to_string()], "")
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
#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::rule_enabled;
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
