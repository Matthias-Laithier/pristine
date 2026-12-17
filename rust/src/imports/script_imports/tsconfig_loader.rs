//! `tsconfig`/`jsconfig` path-alias loading, including `extends`, project
//! references, `${configDir}` expansion, and JSONC input.

use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;
use rustc_hash::FxHashSet;
use serde_json::{Map, Value};

use crate::imports::paths::{join, normpath};

pub const TSCONFIG_NAMES: &[&str] = &["tsconfig.json", "tsconfig.app.json", "jsconfig.json"];
pub const CONFIG_DIR_MARKER: &str = "${configDir}";

static JSON_STRING: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#""(?:[^"\\\n]|\\.)*""#).expect("json string regex is valid"));
static STRING_OR_COMMENT: LazyLock<Regex> = LazyLock::new(|| {
    let pattern = format!(r"{json}|//[^\n]*|/\*.*?\*/", json = JSON_STRING.as_str());
    regex::RegexBuilder::new(&pattern)
        .dot_matches_new_line(true)
        .build()
        .expect("jsonc comment regex is valid")
});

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

fn strip_trailing_commas(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut index = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    while index < bytes.len() {
        let byte = bytes[index];
        if in_string {
            out.push(byte);
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                in_string = false;
            }
            index += 1;
            continue;
        }
        if byte == b'"' {
            in_string = true;
            out.push(byte);
            index += 1;
            continue;
        }
        if byte == b',' {
            let mut probe = index + 1;
            while probe < bytes.len() && bytes[probe].is_ascii_whitespace() {
                probe += 1;
            }
            if probe < bytes.len() && matches!(bytes[probe], b'}' | b']') {
                index += 1;
                continue;
            }
        }
        out.push(byte);
        index += 1;
    }
    String::from_utf8(out).unwrap_or_default()
}

/// `parse_jsonc`: strict JSON first, then comment/trailing-comma tolerant.
pub fn parse_jsonc(text: &str) -> Option<Value> {
    let stripped = text.strip_prefix('\u{feff}').unwrap_or(text);
    if let Ok(value) = serde_json::from_str::<Value>(stripped) {
        return Some(value);
    }
    let without_comments = STRING_OR_COMMENT.replace_all(stripped, |captures: &regex::Captures<'_>| {
        let matched = captures.get(0).map(|matched| matched.as_str()).unwrap_or("");
        if matched.starts_with('"') {
            matched.to_string()
        } else {
            String::from(" ")
        }
    });
    serde_json::from_str::<Value>(&strip_trailing_commas(&without_comments)).ok()
}

fn read_json(path: &Path) -> Option<Map<String, Value>> {
    let bytes = std::fs::read(path).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    let parsed = serde_json::from_str::<Value>(&text)
        .ok()
        .or_else(|| parse_jsonc(&text))?;
    match parsed {
        Value::Object(map) => Some(map),
        _ => None,
    }
}

fn expand(value: &str, owner_dir: &str) -> String {
    value.replace(CONFIG_DIR_MARKER, owner_dir)
}

fn resolve_existing(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn resolve_config_ref(base_dir: &Path, raw_ref: &str) -> Option<PathBuf> {
    if !raw_ref.starts_with('.') {
        return None;
    }
    let candidate = base_dir.join(raw_ref);
    if candidate.is_file() {
        return Some(resolve_existing(&candidate));
    }
    if candidate.is_dir() && candidate.join("tsconfig.json").is_file() {
        return Some(resolve_existing(&candidate.join("tsconfig.json")));
    }
    if !raw_ref.ends_with(".json") {
        let with_extension = base_dir.join(format!("{raw_ref}.json"));
        if with_extension.is_file() {
            return Some(resolve_existing(&with_extension));
        }
    }
    None
}

fn extends_paths(data: &Map<String, Value>, base_dir: &Path) -> Vec<PathBuf> {
    let items: Vec<&str> = match data.get("extends") {
        Some(Value::String(value)) => vec![value.as_str()],
        Some(Value::Array(values)) => values.iter().filter_map(Value::as_str).collect(),
        _ => Vec::new(),
    };
    items
        .into_iter()
        .filter_map(|item| resolve_config_ref(base_dir, item))
        .collect()
}

fn reference_paths(data: &Map<String, Value>, base_dir: &Path) -> Vec<PathBuf> {
    let Some(Value::Array(entries)) = data.get("references") else {
        return Vec::new();
    };
    entries
        .iter()
        .filter_map(Value::as_object)
        .filter_map(|entry| entry.get("path").and_then(Value::as_str))
        .filter_map(|path| resolve_config_ref(base_dir, path))
        .collect()
}

fn extract_rules(raw_paths: Option<&Value>, base_dir: &str, owner_dir: &str) -> Vec<TsPathRule> {
    let Some(Value::Object(paths)) = raw_paths else {
        return Vec::new();
    };
    let mut rules = Vec::new();
    for (pattern, targets) in paths {
        let Value::Array(items) = targets else {
            continue;
        };
        let clean: Vec<String> = items
            .iter()
            .filter_map(Value::as_str)
            .map(|item| expand(item, owner_dir))
            .collect();
        if !clean.is_empty() {
            rules.push(TsPathRule::new(pattern, base_dir, clean));
        }
    }
    rules
}

fn rule_priority(rule: &TsPathRule) -> (u8, isize) {
    if !rule.has_wildcard {
        return (0, 0);
    }
    (1, -(rule.prefix.len() as isize))
}

fn merge_configs(configs: &[TsPathConfig]) -> Option<TsPathConfig> {
    let mut base_dirs = Vec::new();
    let mut seen_bases = FxHashSet::default();
    let mut rules: Vec<TsPathRule> = Vec::new();
    let mut seen_rules = FxHashSet::default();
    for config in configs {
        for base in &config.base_dirs {
            if seen_bases.insert(base.clone()) {
                base_dirs.push(base.clone());
            }
        }
        for rule in &config.rules {
            if seen_rules.insert(rule.clone()) {
                rules.push(rule.clone());
            }
        }
    }
    rules.sort_by_key(rule_priority);
    if base_dirs.is_empty() && rules.is_empty() {
        None
    } else {
        Some(TsPathConfig { base_dirs, rules })
    }
}

fn compiler_options(data: &Map<String, Value>) -> Map<String, Value> {
    match data.get("compilerOptions") {
        Some(Value::Object(options)) => options.clone(),
        _ => Map::new(),
    }
}

fn load_inherited(
    data: &Map<String, Value>,
    parent_dir: &Path,
    owner_dir: &str,
    seen: &FxHashSet<PathBuf>,
) -> (Option<String>, Vec<TsPathConfig>) {
    let mut inherited_base = None;
    let mut inherited_configs = Vec::new();
    for parent in extends_paths(data, parent_dir) {
        let (parent_base, parent_config) = load_single(&parent, Some(owner_dir), seen);
        if parent_base.is_some() {
            inherited_base = parent_base;
        }
        if let Some(config) = parent_config {
            inherited_configs.push(config);
        }
    }
    (inherited_base, inherited_configs)
}

fn load_references(data: &Map<String, Value>, parent_dir: &Path, seen: &FxHashSet<PathBuf>) -> Vec<TsPathConfig> {
    reference_paths(data, parent_dir)
        .into_iter()
        .filter_map(|reference| load_single(&reference, None, seen).1)
        .collect()
}

fn load_single(
    config_path: &Path,
    owner_dir: Option<&str>,
    seen: &FxHashSet<PathBuf>,
) -> (Option<String>, Option<TsPathConfig>) {
    let resolved = resolve_existing(config_path);
    if seen.contains(&resolved) || !resolved.is_file() {
        return (None, None);
    }
    let Some(data) = read_json(&resolved) else {
        return (None, None);
    };
    let mut next_seen = seen.clone();
    next_seen.insert(resolved.clone());
    let config_dir = resolved
        .parent()
        .map(|parent| parent.to_string_lossy().into_owned())
        .unwrap_or_else(|| String::from("/"));
    let active_owner = owner_dir.unwrap_or(&config_dir);
    let resolved_parent = resolved.parent().unwrap_or(Path::new("/"));
    let (inherited_base, inherited_configs) = load_inherited(&data, resolved_parent, active_owner, &next_seen);
    let compiler = compiler_options(&data);
    let raw_base = compiler.get("baseUrl").and_then(Value::as_str);
    let own_base = raw_base
        .filter(|value| !value.trim().is_empty())
        .map(|value| norm_path(&config_dir, &expand(value, active_owner)));
    let effective_base = own_base.clone().or(inherited_base);
    let own_rules = extract_rules(
        compiler.get("paths"),
        effective_base.as_deref().unwrap_or(&config_dir),
        active_owner,
    );
    let own_bases: Vec<String> = effective_base.iter().cloned().collect();
    let mut parts = Vec::new();
    if !own_rules.is_empty() || !own_bases.is_empty() {
        parts.push(TsPathConfig {
            base_dirs: own_bases,
            rules: own_rules,
        });
    }
    let inherited_parts: Vec<TsPathConfig> = if matches!(compiler.get("paths"), Some(Value::Object(_))) {
        inherited_configs
            .iter()
            .rev()
            .map(|config| TsPathConfig {
                base_dirs: config.base_dirs.clone(),
                rules: Vec::new(),
            })
            .collect()
    } else {
        inherited_configs.into_iter().rev().collect()
    };
    parts.extend(inherited_parts);
    parts.extend(load_references(&data, resolved_parent, &next_seen));
    (effective_base, merge_configs(&parts))
}

pub fn dir_ts_config(directory: &Path) -> Option<TsPathConfig> {
    let base = directory.to_string_lossy();
    let mut found = Vec::new();
    for name in TSCONFIG_NAMES {
        let candidate = format!("{base}/{name}");
        if Path::new(&candidate).is_file() {
            if let Some(config) = load_single(Path::new(&candidate), None, &FxHashSet::default()).1 {
                found.push(config);
            }
        }
    }
    merge_configs(&found)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            static COUNTER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            let counter = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "pristine-tsconfig-{}-{}-{}",
                std::process::id(),
                label,
                counter
            ));
            std::fs::create_dir_all(&path).expect("temp dir");
            Self(path)
        }

        fn write(&self, name: &str, contents: &str) {
            let path = self.0.join(name);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).expect("parent");
            }
            std::fs::write(path, contents).expect("write fixture");
        }

        fn path(&self) -> String {
            std::fs::canonicalize(&self.0)
                .unwrap_or_else(|_| self.0.clone())
                .to_string_lossy()
                .into_owned()
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn parse_jsonc_handles_comments_and_trailing_commas() {
        let text = "{\n  // line comment\n  \"a\": 1, /* block\n comment */\n  \"b\": [1, 2,],\n}\n";
        let parsed = parse_jsonc(text).expect("jsonc");
        assert_eq!(parsed["a"], 1);
        assert_eq!(parsed["b"][1], 2);
        assert!(parse_jsonc("{ \"a\": \"// not a comment\" }").is_some());
        assert_eq!(parse_jsonc("\u{feff}{\"a\": true}").expect("bom")["a"], true);
        assert!(parse_jsonc("not json").is_none());
    }

    #[test]
    fn norm_path_joins_and_normalises() {
        assert_eq!(norm_path("/repo", "./src/*"), "/repo/src/*");
        assert_eq!(norm_path("/repo/tsconfig", "../src"), "/repo/src");
        assert_eq!(norm_path(".", "src"), "src");
    }

    #[test]
    fn loads_extends_and_replaces_inherited_paths() {
        let dir = TempDir::new("extends");
        dir.write(
            "tsconfig.base.json",
            r#"{"compilerOptions": {"paths": {"@old/*": ["legacy/*"]}}}"#,
        );
        dir.write(
            "tsconfig.json",
            r#"{"extends": "./tsconfig.base.json", "compilerOptions": {"paths": {"*": ["fallback/*"], "@/*": ["src/*"]}}}"#,
        );
        let config = dir_ts_config(&dir.0).expect("config");
        assert_eq!(config.rules.len(), 2);
        let aliased = config.rules.iter().find(|rule| rule.pattern == "@/*").expect("rule");
        assert_eq!(aliased.base_dir, dir.path());
        // `paths` in the child replaces inherited path rules entirely.
        assert!(!config.rules.iter().any(|rule| rule.pattern == "@old/*"));
    }

    #[test]
    fn base_url_and_config_dir_expand_relative_to_owner() {
        let dir = TempDir::new("configdir");
        dir.write(
            "tsconfig.json",
            r##"{"compilerOptions": {"baseUrl": ".", "paths": {"@/*": ["src/*"], "#/*": ["${configDir}/src/*"]}}}"##,
        );
        let config = dir_ts_config(&dir.0).expect("config");
        let aliased = config.rules.iter().find(|rule| rule.pattern == "@/*").expect("rule");
        assert_eq!(aliased.base_dir, dir.path());
        let config_dir = config.rules.iter().find(|rule| rule.pattern == "#/*").expect("rule");
        assert_eq!(config_dir.targets[0], format!("{}/src/*", dir.path()));
    }

    #[test]
    fn references_are_loaded() {
        let dir = TempDir::new("references");
        dir.write(
            "packages/lib/tsconfig.json",
            r#"{"compilerOptions": {"paths": {"lib/*": ["src/*"]}}}"#,
        );
        dir.write("tsconfig.json", r#"{"references": [{"path": "./packages/lib"}]}"#);
        let config = dir_ts_config(&dir.0).expect("config");
        assert!(config.rules.iter().any(|rule| rule.pattern == "lib/*"));
    }

    #[test]
    fn cyclic_extends_does_not_recurse_forever() {
        let dir = TempDir::new("cycle");
        dir.write(
            "a.json",
            r#"{"extends": "./b.json", "compilerOptions": {"paths": {"a/*": ["a/*"]}}}"#,
        );
        dir.write(
            "b.json",
            r#"{"extends": "./a.json", "compilerOptions": {"paths": {"b/*": ["b/*"]}}}"#,
        );
        dir.write("tsconfig.json", r#"{"extends": "./a.json"}"#);
        let config = dir_ts_config(&dir.0).expect("config");
        // `b` defines `paths`, so `a`'s own `paths` replaces inherited rules.
        assert!(config.rules.iter().any(|rule| rule.pattern == "a/*"));
        assert!(!config.rules.iter().any(|rule| rule.pattern == "b/*"));
    }

    #[test]
    fn wildcard_rule_fields() {
        let rule = TsPathRule::new("@/ui/*", "/repo/src", vec!["/repo/src/ui/*".to_string()]);
        assert!(rule.has_wildcard);
        assert_eq!(rule.prefix, "@/ui/");
        assert_eq!(rule.suffix, "");
        let exact = TsPathRule::new("@/ui/btn", "/repo/src", vec!["x".to_string()]);
        assert!(!exact.has_wildcard);
        assert_eq!(exact.prefix, "@/ui/btn");
    }

    #[test]
    fn merges_tsconfig_and_app_config_in_name_order() {
        let dir = TempDir::new("multi");
        dir.write("tsconfig.json", r#"{"compilerOptions": {"paths": {"@/*": ["src/*"]}}}"#);
        dir.write(
            "tsconfig.app.json",
            r#"{"compilerOptions": {"paths": {"@app/*": ["app/*"]}}}"#,
        );
        let config = dir_ts_config(&dir.0).expect("config");
        assert!(config.rules.iter().any(|rule| rule.pattern == "@/*"));
        assert!(config.rules.iter().any(|rule| rule.pattern == "@app/*"));
    }
}
