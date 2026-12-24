use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rustc_hash::FxHashMap;
use serde_json::{Map, Value};

use super::config::{parse_jsonc, read_json};

const CONFIG_FILE_LIMIT_BYTES: u64 = 4 * 1024 * 1024;
type CachedJson = (Option<Arc<Map<String, Value>>>, Option<[u8; 32]>);

#[derive(Debug, Default)]
pub(crate) struct TsConfigProbeRecorder {
    pub(crate) resolved_dirs: Vec<(String, String)>,
    pub(crate) git_probes: Vec<(String, bool)>,
    pub(crate) absent_files: Vec<String>,
    pub(crate) config_files: Vec<(String, String, [u8; 32])>,
    pub(crate) unverifiable: bool,
    resolved_paths: FxHashMap<PathBuf, PathBuf>,
    parsed_configs: FxHashMap<PathBuf, CachedJson>,
}

impl TsConfigProbeRecorder {
    pub(crate) fn record_dir(&mut self, directory: &str, resolved: &str) {
        self.resolved_dirs.push((directory.to_string(), resolved.to_string()));
    }

    pub(crate) fn record_git(&mut self, candidate: &str, exists: bool) {
        let path = if candidate == "/" {
            String::from("/.git")
        } else {
            format!("{candidate}/.git")
        };
        self.git_probes.push((path, exists));
    }

    pub(crate) fn record_absent(&mut self, path: impl Into<String>) {
        self.absent_files.push(path.into());
    }

    pub(super) fn resolve_existing(&mut self, path: &Path) -> PathBuf {
        if let Some(cached) = self.resolved_paths.get(path) {
            return cached.clone();
        }
        let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        self.resolved_paths.insert(path.to_path_buf(), resolved.clone());
        resolved
    }

    fn load_cached_json(&mut self, resolved: &Path) -> CachedJson {
        if let Some(cached) = self.parsed_configs.get(resolved) {
            return cached.clone();
        }
        let entry = match read_verified_bytes(resolved) {
            Some(bytes) => {
                let hash: [u8; 32] = blake3::hash(&bytes).into();
                let text = String::from_utf8_lossy(&bytes);
                let data = parse_jsonc(&text)
                    .and_then(|value| value.as_object().cloned())
                    .map(Arc::new);
                (data, Some(hash))
            }
            None => (read_json(resolved).map(Arc::new), None),
        };
        self.parsed_configs.insert(resolved.to_path_buf(), entry.clone());
        entry
    }
}

fn note_absent(recorder: &mut Option<&mut TsConfigProbeRecorder>, path: &Path) {
    if let Some(rec) = recorder.as_deref_mut() {
        rec.record_absent(path.to_string_lossy().into_owned());
    }
}

pub(super) fn resolve_config_ref(
    base_dir: &Path,
    raw_ref: &str,
    mut recorder: Option<&mut TsConfigProbeRecorder>,
) -> Option<PathBuf> {
    if !raw_ref.starts_with('.') {
        return None;
    }
    let candidate = base_dir.join(raw_ref);
    if candidate.is_file() {
        return Some(candidate);
    }
    note_absent(&mut recorder, &candidate);
    let dir_tsconfig = candidate.join("tsconfig.json");
    if candidate.is_dir() && dir_tsconfig.is_file() {
        return Some(dir_tsconfig);
    }
    note_absent(&mut recorder, &dir_tsconfig);
    if !raw_ref.ends_with(".json") {
        let with_ext = base_dir.join(format!("{raw_ref}.json"));
        if with_ext.is_file() {
            return Some(with_ext);
        }
        note_absent(&mut recorder, &with_ext);
    }
    None
}

pub(super) fn extends_paths(
    data: &Map<String, Value>,
    base_dir: &Path,
    mut recorder: Option<&mut TsConfigProbeRecorder>,
) -> Vec<PathBuf> {
    let items: Vec<&str> = match data.get("extends") {
        Some(Value::String(value)) => vec![value.as_str()],
        Some(Value::Array(values)) => values.iter().filter_map(Value::as_str).collect(),
        _ => Vec::new(),
    };
    items
        .into_iter()
        .filter_map(|item| resolve_config_ref(base_dir, item, recorder.as_deref_mut()))
        .collect()
}

pub(super) fn reference_paths(
    data: &Map<String, Value>,
    base_dir: &Path,
    mut recorder: Option<&mut TsConfigProbeRecorder>,
) -> Vec<PathBuf> {
    let Some(Value::Array(entries)) = data.get("references") else {
        return Vec::new();
    };
    entries
        .iter()
        .filter_map(Value::as_object)
        .filter_map(|entry| entry.get("path").and_then(Value::as_str))
        .filter_map(|path| resolve_config_ref(base_dir, path, recorder.as_deref_mut()))
        .collect()
}

pub(crate) fn read_verified_bytes(resolved: &Path) -> Option<Vec<u8>> {
    let file = File::open(resolved).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > CONFIG_FILE_LIMIT_BYTES {
        return None;
    }
    let capacity = usize::try_from(meta.len()).ok()?;
    let mut bytes = Vec::with_capacity(capacity);
    file.take(CONFIG_FILE_LIMIT_BYTES + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 <= CONFIG_FILE_LIMIT_BYTES).then_some(bytes)
}

pub(super) fn read_json_recorded(
    requested: &Path,
    resolved: &Path,
    recorder: Option<&mut TsConfigProbeRecorder>,
) -> Option<Arc<Map<String, Value>>> {
    let Some(recorder) = recorder else {
        return read_json(resolved).map(Arc::new);
    };
    let (data, hash) = recorder.load_cached_json(resolved);
    match hash {
        Some(hash) => recorder.config_files.push((
            requested.to_string_lossy().into_owned(),
            resolved.to_string_lossy().into_owned(),
            hash,
        )),
        None => recorder.unverifiable = true,
    }
    data
}
