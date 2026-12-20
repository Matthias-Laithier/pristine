use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use super::config::{parse_jsonc, read_json};

const CONFIG_FILE_LIMIT_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Debug, Default)]
pub(crate) struct TsConfigProbeRecorder {
    pub(crate) resolved_dirs: Vec<(String, String)>,
    pub(crate) git_probes: Vec<(String, bool)>,
    pub(crate) absent_files: Vec<String>,
    pub(crate) config_files: Vec<(String, String, [u8; 32])>,
    pub(crate) unverifiable: bool,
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
) -> Option<Map<String, Value>> {
    let Some(recorder) = recorder else {
        return read_json(resolved);
    };
    let Some(bytes) = read_verified_bytes(resolved) else {
        recorder.unverifiable = true;
        return read_json(resolved);
    };
    let hash: [u8; 32] = blake3::hash(&bytes).into();
    recorder.config_files.push((
        requested.to_string_lossy().into_owned(),
        resolved.to_string_lossy().into_owned(),
        hash,
    ));
    let text = String::from_utf8_lossy(&bytes);
    parse_jsonc(&text)?.as_object().cloned()
}
