use std::fs;
use std::path::{Path, PathBuf};
use std::sync::PoisonError;

use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::contract::{CONTRACT_FILE, PYPROJECT_FILE};
use crate::files::paths::fresh_dir_markers_snapshot;
use crate::files::paths::markers::CONTRACT_BOUNDARY_BITS;

use super::super::OutcomeCache;
use super::super::stats::StatLookup;

const CONTRACT_DIR_PARALLEL_MIN: usize = 32;
const CONTRACT_HASH_PARALLEL_MIN: usize = 4;

pub(in super::super) type DirContractHashes<'a> = FxHashMap<&'a Path, Option<[u8; 32]>>;

impl OutcomeCache {
    pub(in super::super) fn contract_hash(&self, path: &str) -> Option<[u8; 32]> {
        hash_contract_at(&self.resolve_path(path))
    }

    pub(in super::super) fn resolve_contract_hash(
        &self,
        path: &str,
        stat: &StatLookup,
        dir_contracts: Option<&DirContractHashes<'_>>,
    ) -> Option<[u8; 32]> {
        match (stat, dir_contracts) {
            (StatLookup::Regular(_), Some(hashes)) => hashes
                .get(parent_key(path))
                .copied()
                .unwrap_or_else(|| self.contract_hash(path)),
            _ => self.contract_hash(path),
        }
    }

    pub(super) fn batch_contract_hashes<'a>(&self, paths: &'a [String]) -> DirContractHashes<'a> {
        self.batch_contract_hashes_for(
            paths
                .iter()
                .map(String::as_str)
                .filter(|path| self.entries.contains_key(*path)),
        )
    }

    pub(in super::super) fn batch_contract_hashes_for<'a>(
        &self,
        paths: impl Iterator<Item = &'a str>,
    ) -> DirContractHashes<'a> {
        let dirs = collect_candidate_dirs(paths);
        let boundaries = self.find_contract_boundaries(&dirs);
        let mut hashes = self.hash_contract_boundaries(&boundaries, dirs.len());
        for dir in dirs {
            if !hashes.contains_key(dir) {
                let resolved = self.resolve_inherited_hash(dir, &hashes);
                hashes.insert(dir, resolved);
            }
        }
        hashes
    }

    fn hash_contract_boundaries<'a>(&self, boundaries: &[&'a Path], capacity: usize) -> DirContractHashes<'a> {
        let mut hashes: DirContractHashes<'a> = FxHashMap::with_capacity_and_hasher(capacity, Default::default());
        if boundaries.len() >= CONTRACT_HASH_PARALLEL_MIN {
            let computed: Vec<(&'a Path, Option<[u8; 32]>)> = boundaries
                .par_iter()
                .copied()
                .map(|dir| (dir, self.contract_hash_for_dir(dir)))
                .collect();
            hashes.extend(computed);
            return hashes;
        }
        for &dir in boundaries {
            hashes.insert(dir, self.contract_hash_for_dir(dir));
        }
        hashes
    }

    fn find_contract_boundaries<'a>(&self, dirs: &[&'a Path]) -> Vec<&'a Path> {
        let markers = fresh_dir_markers_snapshot();
        let guard = markers
            .as_ref()
            .map(|shared| shared.lock().unwrap_or_else(PoisonError::into_inner));
        let marker_map = guard.as_deref();
        if dirs.len() >= CONTRACT_DIR_PARALLEL_MIN {
            dirs.par_iter()
                .copied()
                .filter(|dir| self.is_contract_boundary(dir, marker_map))
                .collect()
        } else {
            dirs.iter()
                .copied()
                .filter(|dir| self.is_contract_boundary(dir, marker_map))
                .collect()
        }
    }

    fn resolve_inherited_hash(&self, dir: &Path, hashes: &DirContractHashes<'_>) -> Option<[u8; 32]> {
        let mut cursor = dir.parent();
        while let Some(ancestor) = cursor {
            if let Some(&hash) = hashes.get(ancestor) {
                return hash;
            }
            cursor = ancestor.parent();
        }
        self.contract_hash_for_dir(dir)
    }

    fn is_contract_boundary(&self, dir: &Path, markers: Option<&FxHashMap<PathBuf, u32>>) -> bool {
        if dir.as_os_str().is_empty() || dir == Path::new(".") || dir.parent().is_none() {
            return true;
        }
        let mut probe = self.resolve_dir(dir);
        if let Some(mask) = markers.and_then(|map| map.get(&probe).copied()) {
            return mask & CONTRACT_BOUNDARY_BITS != 0;
        }
        let Ok(meta) = fs::symlink_metadata(&probe) else {
            return true;
        };
        if !meta.is_dir() {
            return true;
        }
        has_contract_marker(&mut probe)
    }

    fn resolve_dir(&self, dir: &Path) -> PathBuf {
        if dir.as_os_str().is_empty() {
            self.base_directory.clone()
        } else if dir.is_absolute() {
            dir.to_path_buf()
        } else {
            self.base_directory.join(dir)
        }
    }

    fn contract_hash_for_dir(&self, dir: &Path) -> Option<[u8; 32]> {
        hash_contract_at(&self.resolve_dir(dir))
    }
}

fn collect_candidate_dirs<'a>(paths: impl Iterator<Item = &'a str>) -> Vec<&'a Path> {
    let mut unique: FxHashSet<&'a Path> = FxHashSet::default();
    for path in paths {
        add_ancestors(parent_key(path), &mut unique);
    }
    unique.into_iter().collect()
}

pub(super) fn parent_key(path: &str) -> &Path {
    Path::new(path).parent().unwrap_or_else(|| Path::new(""))
}

fn add_ancestors<'a>(mut dir: &'a Path, unique: &mut FxHashSet<&'a Path>) {
    while unique.insert(dir) {
        let Some(parent) = dir.parent() else {
            break;
        };
        dir = parent;
    }
}

fn has_contract_marker(dir: &mut PathBuf) -> bool {
    for marker in [CONTRACT_FILE, PYPROJECT_FILE, ".git"] {
        dir.push(marker);
        let found = fs::symlink_metadata(&*dir).is_ok();
        dir.pop();
        if found {
            return true;
        }
    }
    false
}

fn hash_contract_at(location: &Path) -> Option<[u8; 32]> {
    let contract = crate::contract::load_contract(Some(location)).ok()?;
    Some(blake3::hash(&bincode::serialize(&contract).ok()?).into())
}
