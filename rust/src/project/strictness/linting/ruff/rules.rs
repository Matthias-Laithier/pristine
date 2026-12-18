use rustc_hash::FxHashSet;
use serde_json::{Map, Value};

use crate::project::repository::manifests::{array, table};
use crate::project::repository::paths::contains_word;

const REQUIRED_RULES: &str = "S ASYNC DTZ G T20 FBT BLE ARG ERA B UP RUF PLC0415";
const RULE_SATISFIERS: &[(&str, &[&str])] = &[("PLC0415", &["PLC0415", "PLC", "PL"])];
const BROAD_RUFF_EXCLUDES: &str = "* ** *.py **/*.py src src/* src/** app app/* app/**";
fn universal_pattern(pattern: &str) -> bool {
    if matches!(pattern, "*" | "**" | "*.py" | "**/*.py") {
        return true;
    }
    let Some(scope) = pattern.strip_prefix("src/").or_else(|| pattern.strip_prefix("app/")) else {
        return false;
    };
    matches!(scope, "**" | "**/*.py" | "*.py")
}
fn rule_satisfied(rule: &str, selected: &FxHashSet<String>, ignored: &FxHashSet<String>, select_all: bool) -> bool {
    let (selected_any, ignored_any) = match RULE_SATISFIERS.iter().find(|(name, _)| *name == rule) {
        Some((_, codes)) => (
            select_all || codes.iter().any(|code| selected.contains(*code)),
            codes.iter().any(|code| ignored.contains(*code)),
        ),
        None => (select_all || selected.contains(rule), ignored.contains(rule)),
    };
    selected_any && !ignored_any
}
fn rule_values(lint: &Map<String, Value>, key: &str, extended: &str) -> Vec<String> {
    array(lint, key)
        .into_iter()
        .chain(array(lint, extended))
        .filter_map(|value| value.as_str().map(str::to_string))
        .collect()
}
fn universal_mapping_ignores(mapping: &Map<String, Value>) -> FxHashSet<String> {
    mapping
        .iter()
        .filter(|(pattern, _)| universal_pattern(pattern))
        .flat_map(|(_, rules)| rules.as_array().into_iter().flatten())
        .filter_map(|value| value.as_str().map(str::to_string))
        .collect()
}
fn ignored_codes(lint: &Map<String, Value>) -> FxHashSet<String> {
    let mut ignored: FxHashSet<String> = rule_values(lint, "ignore", "extend-ignore").into_iter().collect();
    for mapping in [table(lint, "per-file-ignores"), table(lint, "extend-per-file-ignores")] {
        ignored.extend(universal_mapping_ignores(&mapping));
    }
    ignored
}
pub fn missing_rules(settings: &Map<String, Value>) -> Vec<String> {
    let lint = table(settings, "lint");
    let selected: FxHashSet<String> = rule_values(&lint, "select", "extend-select").into_iter().collect();
    let ignored = ignored_codes(&lint);
    let select_all = selected.contains("ALL") && !ignored.contains("ALL");
    REQUIRED_RULES
        .split_whitespace()
        .filter(|rule| !rule_satisfied(rule, &selected, &ignored, select_all))
        .map(|rule| rule.to_string())
        .collect()
}
pub(super) fn has_broad_exclude(settings: &Map<String, Value>) -> bool {
    rule_values(settings, "exclude", "extend-exclude")
        .iter()
        .any(|pattern| contains_word(BROAD_RUFF_EXCLUDES, pattern.trim().trim_end_matches('/')))
}
