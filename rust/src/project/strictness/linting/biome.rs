//! Biome rule-set configuration checks.

use serde_json::{Map, Value};

use crate::project::automation::{CHECK_ID, is_configured, is_typescript};
use crate::project::repository::loading::Project;
use crate::project::repository::manifests::table;
use crate::project::repository::tools::tool;
use crate::project::strictness::linting::typescript::react_declared;
use crate::project::strictness::strictness::{
    UnverifiedConfigError, read_json_config, resolve_local_relative, string_list, unverified_finding,
};
use crate::reports::findings::{Finding, Severity};

const BIOME_CONFIGS: &[&str] = &["biome.json", "biome.jsonc"];
const ENABLED_LEVELS: &[&str] = &["error", "warn", "on"];
const BROAD_BIOME_IGNORES: &[&str] = &["*", "**", "**/*", "src", "src/*", "src/**", "app", "app/*", "app/**"];
const BIOME_FIX: &str = "enable linter.rules.recommended = true with noExplicitAny (plus useExhaustiveDependencies and a11y in React projects)";

fn biome_configured(project: &Project) -> bool {
    let biome = tool("biome").expect("biome tool");
    let Some(manifest) = project.root_manifest(biome.ecosystem) else {
        return false;
    };
    let entries: rustc_hash::FxHashSet<String> = project.entries.iter().cloned().collect();
    is_typescript(project, project.manifests(biome.ecosystem))
        && is_configured(biome, std::slice::from_ref(manifest), &entries)
}

fn merge_tables(base: &Map<String, Value>, child: &Map<String, Value>) -> Map<String, Value> {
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

fn load_biome_config(
    project: &Project,
    path: &str,
    visited: &std::collections::BTreeSet<String>,
) -> Result<Map<String, Value>, UnverifiedConfigError> {
    if visited.contains(path) {
        return Err(UnverifiedConfigError::new(
            path,
            format!("the extends chain of {path} is circular"),
        ));
    }
    let document = read_json_config(project, path)?;
    let bases = string_list(&document, "extends");
    if bases.is_empty() {
        return Ok(document);
    }
    let mut merged: Map<String, Value> = Map::new();
    for name in bases {
        if !name.starts_with("./") && !name.starts_with("../") {
            return Err(UnverifiedConfigError::new(
                path,
                format!("{path} extends {name}, which is not a local file"),
            ));
        }
        let target = resolve_local_relative(project, path, &name, &[""])?;
        let mut next_visited = visited.clone();
        next_visited.insert(path.to_string());
        merged = merge_tables(&merged, &load_biome_config(project, &target, &next_visited)?);
    }
    Ok(merge_tables(&merged, &document))
}

fn biome_rule_enabled(value: &Value) -> bool {
    match value {
        Value::String(value) => ENABLED_LEVELS.contains(&value.as_str()),
        Value::Object(value) => value
            .get("level")
            .and_then(Value::as_str)
            .is_some_and(|level| ENABLED_LEVELS.contains(&level)),
        _ => false,
    }
}

fn group_active(group_value: Option<&Value>, inherited: bool, rule_name: Option<&str>) -> bool {
    let Some(group_value) = group_value else {
        return inherited;
    };
    if group_value.as_str() == Some("off") {
        return false;
    }
    if group_value.as_str() == Some("on") {
        return true;
    }
    let Value::Object(group) = group_value else {
        return inherited;
    };
    if let Some(rule_name) = rule_name {
        if let Some(value) = group.get(rule_name) {
            return biome_rule_enabled(value);
        }
    }
    let flags: Vec<bool> = ["all", "recommended"]
        .iter()
        .filter_map(|key| group.get(*key).and_then(Value::as_bool))
        .collect();
    if !flags.is_empty() {
        return flags.iter().any(|flag| *flag);
    }
    inherited
}

fn missing_biome_rules(project: &Project, document: &Map<String, Value>) -> Vec<String> {
    let linter = table(document, "linter");
    if linter.get("enabled") == Some(&Value::Bool(false)) {
        return vec!["linter.enabled".to_string()];
    }
    let rules = table(&linter, "rules");
    let recommended =
        rules.get("all") == Some(&Value::Bool(true)) || rules.get("recommended") != Some(&Value::Bool(false));
    let mut missing: Vec<String> = Vec::new();
    if !recommended {
        missing.push("recommended".to_string());
    }
    if !group_active(rules.get("suspicious"), recommended, Some("noExplicitAny")) {
        missing.push("noExplicitAny".to_string());
    }
    if !react_declared(project) {
        return missing;
    }
    if !group_active(rules.get("correctness"), recommended, Some("useExhaustiveDependencies")) {
        missing.push("useExhaustiveDependencies".to_string());
    }
    if !group_active(rules.get("a11y"), recommended, None) {
        missing.push("a11y".to_string());
    }
    missing
}

fn has_broad_biome_ignore(document: &Map<String, Value>) -> bool {
    let mut patterns = string_list(&table(document, "files"), "ignore");
    patterns.extend(string_list(&table(document, "linter"), "ignore"));
    let includes = string_list(&table(document, "files"), "includes");
    patterns.extend(
        includes
            .iter()
            .filter(|pattern| pattern.starts_with('!'))
            .map(|pattern| pattern[1..].to_string()),
    );
    patterns
        .iter()
        .any(|pattern| BROAD_BIOME_IGNORES.contains(&pattern.trim().trim_end_matches('/')))
}

/// Biome rule-set findings for a configured TypeScript project.
pub fn biome_shortfall(project: &Project) -> Vec<Finding> {
    if !biome_configured(project) {
        return Vec::new();
    }
    let Some(path) = BIOME_CONFIGS
        .iter()
        .find(|name| project.entries.contains(**name))
        .map(|name| (*name).to_string())
    else {
        return vec![Finding::code(
            project.shown("package.json"),
            1,
            CHECK_ID,
            Severity::Error,
            format!("Biome has no biome.json or biome.jsonc enabling the required rule sets; {BIOME_FIX}"),
        )];
    };
    let config = match load_biome_config(project, &path, &std::collections::BTreeSet::new()) {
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
    let missing = missing_biome_rules(project, &config);
    let mut findings = Vec::new();
    if has_broad_biome_ignore(&config) {
        findings.push(Finding::code(
            project.shown(&path),
            1,
            CHECK_ID,
            Severity::Error,
            "Biome ignores source directories broadly; remove broad source patterns from files/linter ignore",
        ));
    }
    if !missing.is_empty() {
        findings.push(Finding::code(
            project.shown(&path),
            1,
            CHECK_ID,
            Severity::Error,
            format!(
                "Biome does not enable the required rule sets ({}); {BIOME_FIX}",
                missing.join(", ")
            ),
        ));
    }
    findings
}
