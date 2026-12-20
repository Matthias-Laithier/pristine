use std::borrow::Cow;
use std::hash::Hash;

use rustc_hash::FxHashSet;
use serde_json::{Map, Value};

use crate::imports::edges::cwd_realpath;
use crate::imports::paths::{join, normpath};

pub const TSCONFIG_NAMES: &[&str] = &["tsconfig.json", "tsconfig.app.json", "jsconfig.json"];
pub const CONFIG_DIR_MARKER: &str = "${configDir}";

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TsPathRule {
    pub pattern: String,
    pub base_dir: String,
    pub targets: Vec<String>,
    pub has_wildcard: bool,
    pub prefix: String,
    pub suffix: String,
}

impl TsPathRule {
    pub fn new(pattern: impl Into<String>, base_dir: impl Into<String>, targets: Vec<String>) -> Self {
        let pattern = pattern.into();
        let (has_wildcard, prefix, suffix) = match pattern.split_once('*') {
            Some((prefix, suffix)) => (true, prefix.to_string(), suffix.to_string()),
            None => (false, pattern.clone(), String::new()),
        };
        Self {
            pattern,
            base_dir: base_dir.into(),
            targets,
            has_wildcard,
            prefix,
            suffix,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct TsPathConfig {
    pub base_dirs: Vec<String>,
    pub rules: Vec<TsPathRule>,
}

pub fn norm_path(base_dir: &str, relative: &str) -> String {
    normpath(&join(base_dir, relative))
}

fn exact_targets(specifier: &str, rule: &TsPathRule) -> Vec<String> {
    if specifier != rule.prefix {
        return Vec::new();
    }
    rule.targets
        .iter()
        .map(|target| norm_path(&rule.base_dir, target))
        .collect()
}

fn rule_targets(specifier: &str, rule: &TsPathRule) -> Vec<String> {
    if !rule.has_wildcard {
        return exact_targets(specifier, rule);
    }
    let prefix = rule.prefix.as_str();
    let suffix = rule.suffix.as_str();
    if !specifier.starts_with(prefix)
        || (!suffix.is_empty() && !specifier.ends_with(suffix))
        || specifier.len() < prefix.len() + suffix.len()
    {
        return Vec::new();
    }
    let end = specifier.len() - suffix.len();
    let matched = &specifier[prefix.len()..end];
    rule.targets
        .iter()
        .map(|target| norm_path(&rule.base_dir, &target.replacen('*', matched, 1)))
        .collect()
}

fn relative_to_cwd(resolved: &str, cwd: &str, prefix: &str) -> String {
    if resolved == cwd {
        String::from(".")
    } else {
        resolved.strip_prefix(prefix).unwrap_or(resolved).to_string()
    }
}

pub fn alias_targets(specifier: &str, config: &TsPathConfig, current: Option<&str>) -> Vec<String> {
    let cwd: Cow<'_, str> = match current {
        Some(value) => Cow::Borrowed(value),
        None => Cow::Owned(cwd_realpath()),
    };
    let prefix = format!("{}/", cwd.trim_end_matches('/'));
    let mut targets: Vec<String> = config
        .rules
        .iter()
        .flat_map(|rule| rule_targets(specifier, rule))
        .map(|resolved| relative_to_cwd(&resolved, &cwd, &prefix))
        .collect();
    targets.extend(config.base_dirs.iter().map(|base_dir| {
        let resolved = norm_path(base_dir, specifier);
        relative_to_cwd(&resolved, &cwd, &prefix)
    }));
    targets
}

pub(super) fn extract_rules(raw_paths: Option<&Value>, base_dir: &str, owner_dir: &str) -> Vec<TsPathRule> {
    let Some(Value::Object(paths)) = raw_paths else {
        return Vec::new();
    };
    paths
        .iter()
        .filter_map(|(pattern, targets)| {
            let Value::Array(items) = targets else {
                return None;
            };
            let clean: Vec<String> = items
                .iter()
                .filter_map(Value::as_str)
                .map(|item| item.replace(CONFIG_DIR_MARKER, owner_dir))
                .collect();
            (!clean.is_empty()).then(|| TsPathRule::new(pattern, base_dir, clean))
        })
        .collect()
}

fn rule_priority(rule: &TsPathRule) -> (u8, isize) {
    if !rule.has_wildcard {
        return (0, 0);
    }
    (1, -(rule.prefix.len() as isize))
}

#[inline]
fn extend_unique<T>(target: &mut Vec<T>, seen: &mut FxHashSet<T>, values: impl IntoIterator<Item = T>)
where
    T: Clone + Eq + Hash,
{
    target.extend(values.into_iter().filter(|value| seen.insert(value.clone())));
}

pub(super) fn merge_configs(configs: &[TsPathConfig]) -> Option<TsPathConfig> {
    let mut base_dirs = Vec::new();
    let mut seen_bases = FxHashSet::default();
    let mut rules: Vec<TsPathRule> = Vec::new();
    let mut seen_rules = FxHashSet::default();
    for config in configs {
        extend_unique(&mut base_dirs, &mut seen_bases, config.base_dirs.iter().cloned());
        extend_unique(&mut rules, &mut seen_rules, config.rules.iter().cloned());
    }
    rules.sort_by_key(rule_priority);
    (!base_dirs.is_empty() || !rules.is_empty()).then_some(TsPathConfig { base_dirs, rules })
}

pub(super) fn compiler_options(data: &Map<String, Value>) -> Map<String, Value> {
    data.get("compilerOptions")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default()
}

pub fn parse_jsonc(text: &str) -> Option<Value> {
    crate::project::strictness::jsonc::parse_jsonc(text).ok()
}

pub(super) fn read_json(path: &std::path::Path) -> Option<Map<String, Value>> {
    let bytes = std::fs::read(path).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    parse_jsonc(&text)?.as_object().cloned()
}
