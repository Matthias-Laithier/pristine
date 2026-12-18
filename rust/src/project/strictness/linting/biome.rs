use std::collections::BTreeSet;

use serde_json::{Map, Value};

use crate::project::repository::loading::Project;
use crate::project::repository::manifests::table;
use crate::project::strictness::linting::shared::{
    UnverifiedConfigError as ConfigError, error_finding, read_json_config, resolve_local_relative, string_list,
    unverified_finding,
};
use crate::project::strictness::linting::typescript::react_declared;
use crate::reports::findings::Finding;

const BIOME_CONFIGS: &[&str] = &["biome.json", "biome.jsonc"];
const BIOME_FIX: &str = "enable linter.rules.recommended = true with noExplicitAny (plus useExhaustiveDependencies and a11y in React projects)";
const ENABLED_LEVELS: &[&str] = &["error", "warn", "on"];
const BROAD_BIOME_IGNORES: &[&str] = &["*", "**", "**/*", "src", "src/*", "src/**", "app", "app/*", "app/**"];
type Settings = Map<String, Value>;
type CheckResult<T> = Result<T, ConfigError>;
fn config_path(project: &Project) -> Option<String> {
    BIOME_CONFIGS
        .iter()
        .find(|name| project.entries.contains(**name))
        .map(|name| (*name).to_string())
}
fn merge_tables(base: &Settings, child: &Settings) -> Settings {
    let mut merged = base.clone();
    for (key, value) in child {
        let next = match (merged.get(key), value) {
            (Some(Value::Object(prior)), Value::Object(value)) => Value::Object(merge_tables(prior, value)),
            _ => value.clone(),
        };
        merged.insert(key.clone(), next);
    }
    merged
}
fn local_base(project: &Project, path: &str, name: &str) -> CheckResult<String> {
    if !name.starts_with("./") && !name.starts_with("../") {
        return Err(ConfigError::new(
            path,
            format!("{path} extends {name}, which is not a local file"),
        ));
    }
    resolve_local_relative(project, path, name, &[""])
}
fn load(project: &Project, path: &str, visited: &BTreeSet<String>) -> CheckResult<Settings> {
    if visited.contains(path) {
        return Err(ConfigError::new(
            path,
            format!("the extends chain of {path} is circular"),
        ));
    }
    let document = read_json_config(project, path)?;
    let bases = string_list(&document, "extends");
    if bases.is_empty() {
        return Ok(document);
    }
    let mut merged: Settings = Map::new();
    for name in bases {
        let target = local_base(project, path, &name)?;
        let mut next_visited = visited.clone();
        next_visited.insert(path.to_string());
        merged = merge_tables(&merged, &load(project, &target, &next_visited)?);
    }
    Ok(merge_tables(&merged, &document))
}
fn rule_enabled(value: &Value) -> bool {
    let level = value.as_str().or_else(|| value.get("level").and_then(Value::as_str));
    level.is_some_and(|level| ENABLED_LEVELS.contains(&level))
}
fn group_active(group_value: Option<&Value>, inherited: bool, rule_name: Option<&str>) -> bool {
    let group = match group_value {
        Some(Value::Object(group)) => group,
        Some(Value::String(value)) if value == "off" => return false,
        Some(Value::String(value)) if value == "on" => return true,
        _ => return inherited,
    };
    if let Some(value) = rule_name.and_then(|name| group.get(name)) {
        return rule_enabled(value);
    }
    let flags = ["all", "recommended"].map(|key| group.get(key).and_then(Value::as_bool));
    if flags.iter().all(Option::is_none) {
        return inherited;
    }
    flags.into_iter().flatten().any(std::convert::identity)
}
fn check_rule(missing: &mut Vec<String>, active: bool, name: &str) {
    if !active {
        missing.push(name.to_string());
    }
}
fn missing_rules(project: &Project, document: &Map<String, Value>) -> Vec<String> {
    let linter = table(document, "linter");
    if linter.get("enabled") == Some(&Value::Bool(false)) {
        return vec!["linter.enabled".to_string()];
    }
    let rules = table(&linter, "rules");
    let recommended =
        rules.get("all") == Some(&Value::Bool(true)) || rules.get("recommended") != Some(&Value::Bool(false));
    let mut missing: Vec<String> = Vec::new();
    check_rule(&mut missing, recommended, "recommended");
    let suspicious = group_active(rules.get("suspicious"), recommended, Some("noExplicitAny"));
    check_rule(&mut missing, suspicious, "noExplicitAny");
    if !react_declared(project) {
        return missing;
    }
    let correctness = group_active(rules.get("correctness"), recommended, Some("useExhaustiveDependencies"));
    check_rule(&mut missing, correctness, "useExhaustiveDependencies");
    check_rule(&mut missing, group_active(rules.get("a11y"), recommended, None), "a11y");
    missing
}
fn has_broad_ignore(document: &Map<String, Value>) -> bool {
    let mut patterns = string_list(&table(document, "files"), "ignore");
    patterns.extend(string_list(&table(document, "linter"), "ignore"));
    patterns.extend(
        string_list(&table(document, "files"), "includes")
            .iter()
            .filter_map(|pattern| pattern.strip_prefix('!').map(str::to_string)),
    );
    patterns
        .iter()
        .any(|pattern| BROAD_BIOME_IGNORES.contains(&pattern.trim().trim_end_matches('/')))
}
fn evaluated_findings(project: &Project, path: &str, config: &Settings) -> Vec<Finding> {
    let mut findings = Vec::new();
    if has_broad_ignore(config) {
        findings.push(error_finding(
            project,
            path,
            "Biome ignores source directories broadly; remove broad source patterns from files/linter ignore",
        ));
    }
    let missing = missing_rules(project, config);
    if !missing.is_empty() {
        findings.push(error_finding(
            project,
            path,
            format!(
                "Biome does not enable the required rule sets ({}); {BIOME_FIX}",
                missing.join(", ")
            ),
        ));
    }
    findings
}
pub fn biome_shortfall(project: &Project) -> Vec<Finding> {
    if !super::typescript_configured(project, "biome") {
        return Vec::new();
    }
    let Some(path) = config_path(project) else {
        return vec![error_finding(
            project,
            "package.json",
            format!("Biome has no biome.json or biome.jsonc enabling the required rule sets; {BIOME_FIX}"),
        )];
    };
    let config = match load(project, &path, &BTreeSet::new()) {
        Ok(config) => config,
        Err(error) => {
            return vec![unverified_finding(
                project,
                &error.path,
                format!(
                    "cannot verify that the Biome rule sets are configured: {}",
                    error.reason
                ),
            )];
        }
    };
    evaluated_findings(project, &path, &config)
}
