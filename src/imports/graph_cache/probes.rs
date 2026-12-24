use std::fs;
use std::path::Path;

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::imports::script_imports::tsconfig::TsConfigLookup;
use crate::imports::script_imports::tsconfig_loader::{TsConfigProbeRecorder, read_verified_bytes};

pub(super) const PROBE_LIMIT: usize = 100_000;
const PARALLEL_PROBE_THRESHOLD: usize = 16;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(super) struct ConfigFileProbe {
    pub requested_path: String,
    pub canonical_path: String,
    pub content_hash: [u8; 32],
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct ScriptResolutionProbes {
    pub resolved_dirs: Vec<(String, String)>,
    pub git_probes: Vec<(String, bool)>,
    pub absent_files: Vec<String>,
    pub config_files: Vec<ConfigFileProbe>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct CargoProbe {
    pub dir: String,
    pub has_cargo_toml: bool,
}

fn sort_dedup<T: Ord>(mut items: Vec<T>) -> Vec<T> {
    items.sort_unstable();
    items.dedup();
    items
}

fn merge_sorted<T: Ord + Clone>(left: &[T], right: Vec<T>) -> Vec<T> {
    let mut combined = left.to_vec();
    combined.extend(right);
    sort_dedup(combined)
}

impl ScriptResolutionProbes {
    pub(super) fn total_len(&self) -> usize {
        self.resolved_dirs.len() + self.git_probes.len() + self.absent_files.len() + self.config_files.len()
    }

    pub(super) fn from_recorder(recorder: TsConfigProbeRecorder) -> Option<Self> {
        if recorder.unverifiable {
            return None;
        }
        let config_files = recorder
            .config_files
            .into_iter()
            .map(|(requested_path, canonical_path, content_hash)| ConfigFileProbe {
                requested_path,
                canonical_path,
                content_hash,
            })
            .collect();
        let probes = Self {
            resolved_dirs: sort_dedup(recorder.resolved_dirs),
            git_probes: sort_dedup(recorder.git_probes),
            absent_files: sort_dedup(recorder.absent_files),
            config_files: sort_dedup(config_files),
        };
        (probes.total_len() <= PROBE_LIMIT).then_some(probes)
    }

    pub(super) fn merge(&self, additional: Self) -> Option<Self> {
        let merged = Self {
            resolved_dirs: merge_sorted(&self.resolved_dirs, additional.resolved_dirs),
            git_probes: merge_sorted(&self.git_probes, additional.git_probes),
            absent_files: merge_sorted(&self.absent_files, additional.absent_files),
            config_files: merge_sorted(&self.config_files, additional.config_files),
        };
        (merged.total_len() <= PROBE_LIMIT).then_some(merged)
    }
}

fn verify_config_file(probe: &ConfigFileProbe) -> bool {
    let Ok(resolved) = fs::canonicalize(&probe.requested_path) else {
        return false;
    };
    if resolved.to_string_lossy().as_ref() != probe.canonical_path || !resolved.is_file() {
        return false;
    }
    read_verified_bytes(&resolved).is_some_and(|bytes| blake3::hash(&bytes).as_bytes() == &probe.content_hash)
}

fn all_probes<T: Sync>(items: &[T], check: impl Fn(&T) -> bool + Sync + Send) -> bool {
    if items.len() >= PARALLEL_PROBE_THRESHOLD {
        items.par_iter().all(check)
    } else {
        items.iter().all(check)
    }
}

pub(super) fn verify_script_probes(probes: &ScriptResolutionProbes, current: &str) -> bool {
    let mut lookup = TsConfigLookup::default();
    let dirs_ok = probes
        .resolved_dirs
        .iter()
        .all(|(dir, expected)| lookup.resolve_dir(dir, Some(current)) == *expected);
    dirs_ok
        && all_probes(&probes.git_probes, |(path, expected)| {
            Path::new(path).exists() == *expected
        })
        && all_probes(&probes.absent_files, |path| !Path::new(path).is_file())
        && all_probes(&probes.config_files, verify_config_file)
}

pub(super) fn verify_cargo_probes(probes: &[CargoProbe]) -> bool {
    all_probes(probes, |probe| {
        Path::new(&probe.dir).join("Cargo.toml").is_file() == probe.has_cargo_toml
    })
}
