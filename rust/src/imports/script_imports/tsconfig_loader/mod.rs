mod config;

pub use config::{CONFIG_DIR_MARKER, TSCONFIG_NAMES, TsPathConfig, TsPathRule, alias_targets, norm_path, parse_jsonc};

use std::path::{Path, PathBuf};

use rustc_hash::FxHashSet;
use serde_json::{Map, Value};

use self::config::{compiler_options, extract_rules, merge_configs, read_json};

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
        inherited_base = parent_base.or(inherited_base);
        inherited_configs.extend(parent_config);
    }
    (inherited_base, inherited_configs)
}

fn load_references(data: &Map<String, Value>, parent_dir: &Path, seen: &FxHashSet<PathBuf>) -> Vec<TsPathConfig> {
    reference_paths(data, parent_dir)
        .into_iter()
        .filter_map(|reference| load_single(&reference, None, seen).1)
        .collect()
}

fn effective_base(
    compiler: &Map<String, Value>,
    config_dir: &str,
    active_owner: &str,
    inherited_base: Option<String>,
) -> Option<String> {
    let own_base = compiler
        .get("baseUrl")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .map(|value| norm_path(config_dir, &value.replace(CONFIG_DIR_MARKER, active_owner)));
    own_base.or(inherited_base)
}

fn own_part(
    compiler: &Map<String, Value>,
    config_dir: &str,
    active_owner: &str,
    effective_base: &Option<String>,
) -> Option<TsPathConfig> {
    let rules = extract_rules(
        compiler.get("paths"),
        effective_base.as_deref().unwrap_or(config_dir),
        active_owner,
    );
    let base_dirs: Vec<String> = effective_base.iter().cloned().collect();
    (!rules.is_empty() || !base_dirs.is_empty()).then_some(TsPathConfig { base_dirs, rules })
}

fn inherited_parts(compiler: &Map<String, Value>, configs: Vec<TsPathConfig>) -> Vec<TsPathConfig> {
    let replace_rules = matches!(compiler.get("paths"), Some(Value::Object(_)));
    configs
        .into_iter()
        .rev()
        .map(|config| {
            if replace_rules {
                TsPathConfig {
                    base_dirs: config.base_dirs,
                    rules: Vec::new(),
                }
            } else {
                config
            }
        })
        .collect()
}

fn config_directory(resolved: &Path) -> String {
    resolved
        .parent()
        .unwrap_or(Path::new("/"))
        .to_string_lossy()
        .into_owned()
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
    let config_dir = config_directory(&resolved);
    let active_owner = owner_dir.unwrap_or(&config_dir);
    let resolved_parent = resolved.parent().unwrap_or(Path::new("/"));
    let (inherited_base, inherited_configs) = load_inherited(&data, resolved_parent, active_owner, &next_seen);
    let compiler = compiler_options(&data);
    let effective_base = effective_base(&compiler, &config_dir, active_owner, inherited_base);
    let mut parts: Vec<TsPathConfig> = own_part(&compiler, &config_dir, active_owner, &effective_base)
        .into_iter()
        .collect();
    parts.extend(inherited_parts(&compiler, inherited_configs));
    parts.extend(load_references(&data, resolved_parent, &next_seen));
    (effective_base, merge_configs(&parts))
}

fn load_named(base: &str, name: &str) -> Option<TsPathConfig> {
    let candidate = format!("{base}/{name}");
    if !Path::new(&candidate).is_file() {
        return None;
    }
    load_single(Path::new(&candidate), None, &FxHashSet::default()).1
}

pub fn dir_ts_config(directory: &Path) -> Option<TsPathConfig> {
    let base = directory.to_string_lossy();
    let found: Vec<TsPathConfig> = TSCONFIG_NAMES
        .iter()
        .filter_map(|name| load_named(&base, name))
        .collect();
    merge_configs(&found)
}
