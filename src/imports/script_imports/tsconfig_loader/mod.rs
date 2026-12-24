mod config;
mod probes;

pub use config::{CONFIG_DIR_MARKER, TSCONFIG_NAMES, TsPathConfig, TsPathRule, alias_targets, norm_path, parse_jsonc};
pub(crate) use probes::{TsConfigProbeRecorder, read_verified_bytes};

use std::path::{Path, PathBuf};

use rustc_hash::FxHashSet;
use serde_json::{Map, Value};

use self::config::{compiler_options, extract_rules, merge_configs};
use self::probes::{extends_paths, read_json_recorded, reference_paths};

fn resolve_existing(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn load_inherited(
    data: &Map<String, Value>,
    parent_dir: &Path,
    owner_dir: &str,
    seen: &FxHashSet<PathBuf>,
    mut recorder: Option<&mut TsConfigProbeRecorder>,
) -> (Option<String>, Vec<TsPathConfig>) {
    let mut inherited_base = None;
    let mut inherited_configs = Vec::new();
    for parent in extends_paths(data, parent_dir, recorder.as_deref_mut()) {
        let (parent_base, parent_config) = load_single(&parent, Some(owner_dir), seen, recorder.as_deref_mut());
        inherited_base = parent_base.or(inherited_base);
        inherited_configs.extend(parent_config);
    }
    (inherited_base, inherited_configs)
}

fn load_references(
    data: &Map<String, Value>,
    parent_dir: &Path,
    seen: &FxHashSet<PathBuf>,
    mut recorder: Option<&mut TsConfigProbeRecorder>,
) -> Vec<TsPathConfig> {
    reference_paths(data, parent_dir, recorder.as_deref_mut())
        .into_iter()
        .filter_map(|reference| load_single(&reference, None, seen, recorder.as_deref_mut()).1)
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

fn assemble_single(
    data: &Map<String, Value>,
    resolved: &Path,
    owner_dir: Option<&str>,
    next_seen: &FxHashSet<PathBuf>,
    mut recorder: Option<&mut TsConfigProbeRecorder>,
) -> (Option<String>, Option<TsPathConfig>) {
    let config_dir = config_directory(resolved);
    let active_owner = owner_dir.unwrap_or(&config_dir);
    let resolved_parent = resolved.parent().unwrap_or(Path::new("/"));
    let (inherited_base, inherited_configs) =
        load_inherited(data, resolved_parent, active_owner, next_seen, recorder.as_deref_mut());
    let compiler = compiler_options(data);
    let effective = effective_base(&compiler, &config_dir, active_owner, inherited_base);
    let mut parts: Vec<TsPathConfig> = own_part(&compiler, &config_dir, active_owner, &effective)
        .into_iter()
        .collect();
    parts.extend(inherited_parts(&compiler, inherited_configs));
    parts.extend(load_references(data, resolved_parent, next_seen, recorder));
    (effective, merge_configs(&parts))
}

fn load_single(
    config_path: &Path,
    owner_dir: Option<&str>,
    seen: &FxHashSet<PathBuf>,
    mut recorder: Option<&mut TsConfigProbeRecorder>,
) -> (Option<String>, Option<TsPathConfig>) {
    let resolved = match recorder.as_deref_mut() {
        Some(rec) => rec.resolve_existing(config_path),
        None => resolve_existing(config_path),
    };
    if seen.contains(&resolved) || !resolved.is_file() {
        if let Some(rec) = recorder {
            rec.unverifiable = true;
        }
        return (None, None);
    }
    let Some(data) = read_json_recorded(config_path, &resolved, recorder.as_deref_mut()) else {
        return (None, None);
    };
    let mut next_seen = seen.clone();
    next_seen.insert(resolved.clone());
    assemble_single(&data, &resolved, owner_dir, &next_seen, recorder)
}

fn load_named(base: &str, name: &str, recorder: Option<&mut TsConfigProbeRecorder>) -> Option<TsPathConfig> {
    let candidate = format!("{base}/{name}");
    if !Path::new(&candidate).is_file() {
        if let Some(recorder) = recorder {
            recorder.record_absent(candidate);
        }
        return None;
    }
    load_single(Path::new(&candidate), None, &FxHashSet::default(), recorder).1
}

pub(crate) fn dir_ts_config_recorded(
    directory: &Path,
    mut recorder: Option<&mut TsConfigProbeRecorder>,
) -> Option<TsPathConfig> {
    let base = directory.to_string_lossy();
    let found: Vec<TsPathConfig> = TSCONFIG_NAMES
        .iter()
        .filter_map(|name| load_named(&base, name, recorder.as_deref_mut()))
        .collect();
    merge_configs(&found)
}

pub fn dir_ts_config(directory: &Path) -> Option<TsPathConfig> {
    dir_ts_config_recorded(directory, None)
}
