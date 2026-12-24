mod merge;

use std::fs;
use std::path::Path;

use rustc_hash::FxHashSet;

use super::OutcomeCache;
use super::entries::{LightOutcome, StatSignature};
use super::store::{
    DELTA_BYTE_LIMIT, DELTA_ENTRY_LIMIT, ENTRY_LIMIT, StoreState, delta_store_path, remove_if_exists, store_signature,
};
use crate::services::cache_files::{acquire_store_lock, atomic_write, ensure_gitignore};

enum DeltaOutcome {
    Written,
    Compact,
    Failed,
}

struct PreparedDelta {
    upserts: FxHashSet<String>,
    deletes: FxHashSet<String>,
    payload: Vec<u8>,
}

impl OutcomeCache {
    pub fn save(&mut self) -> bool {
        if !self.dirty {
            return true;
        }
        if fs::create_dir_all(&self.cache_directory).is_err() || ensure_gitignore(&self.cache_directory).is_err() {
            return false;
        }
        let Some(_lock) = acquire_store_lock(&self.store_path) else {
            return false;
        };
        let delta_path = delta_store_path(&self.store_path);
        self.reconcile_on_disk(&delta_path);
        self.prune_deleted();
        match self.try_write_delta(&delta_path) {
            DeltaOutcome::Written => true,
            DeltaOutcome::Failed => false,
            DeltaOutcome::Compact => self.write_compacted(&delta_path),
        }
    }

    fn try_write_delta(&mut self, delta_path: &Path) -> DeltaOutcome {
        let Some(prepared) = self.prepare_delta() else {
            return DeltaOutcome::Compact;
        };
        if atomic_write(delta_path, &prepared.payload).is_err() {
            return DeltaOutcome::Failed;
        }
        self.store_state.delta_signature = store_signature(delta_path);
        self.store_state.delta_upserts = prepared.upserts;
        self.store_state.delta_deletes = prepared.deletes;
        self.dirty = false;
        self.dirty_keys.clear();
        DeltaOutcome::Written
    }

    fn prepare_delta(&self) -> Option<PreparedDelta> {
        let (base_generation, base_sig) = self.active_base()?;
        let (upserts, deletes) = self.next_delta_keys();
        let ops = upserts.len().saturating_add(deletes.len());
        if ops == 0 || ops > DELTA_ENTRY_LIMIT || ops.saturating_mul(4) > self.store_state.base_entry_count {
            return None;
        }
        let byte_cap = DELTA_BYTE_LIMIT.min(base_sig.size / 2);
        let payload = super::compact::encode_delta(
            &self.entries,
            &self.facts,
            &upserts,
            &deletes,
            &self.toolchain_fingerprint,
            base_generation,
            byte_cap,
        )?;
        Some(PreparedDelta {
            upserts,
            deletes,
            payload,
        })
    }

    fn active_base(&self) -> Option<([u8; 16], StatSignature)> {
        let base_generation = self.store_state.base_generation?;
        let base_sig = self.store_state.base_signature?;
        if self.dirty_keys.is_empty()
            || self.store_state.base_entry_count == 0
            || self.entries.len() > ENTRY_LIMIT
            || store_signature(&self.store_path) != Some(base_sig)
        {
            return None;
        }
        Some((base_generation, base_sig))
    }

    fn write_compacted(&mut self, delta_path: &Path) -> bool {
        self.ensure_facts_loaded();
        let generation = super::compact::next_generation(&self.store_path, self.entries.len());
        let capacity_hint = self.store_state.base_signature.map_or(0, |sig| sig.size as usize);
        let Ok(written_count) = super::compact::write_entries(
            &self.store_path,
            &self.entries,
            &self.facts,
            &self.toolchain_fingerprint,
            generation,
            capacity_hint,
        ) else {
            return false;
        };
        if remove_if_exists(delta_path).is_err() {
            return false;
        }
        self.store_state = StoreState {
            base_signature: store_signature(&self.store_path),
            delta_signature: None,
            base_generation: Some(generation),
            base_entry_count: written_count,
            delta_upserts: FxHashSet::default(),
            delta_deletes: FxHashSet::default(),
        };
        self.reset_base_facts(true);
        self.dirty = false;
        self.dirty_keys.clear();
        true
    }

    fn next_delta_keys(&self) -> (FxHashSet<String>, FxHashSet<String>) {
        let mut upserts = self.store_state.delta_upserts.clone();
        let mut deletes = self.store_state.delta_deletes.clone();
        for path in &self.dirty_keys {
            if self.is_encodable_entry(path) {
                deletes.remove(path);
                upserts.insert(path.clone());
            } else {
                upserts.remove(path);
                deletes.insert(path.clone());
            }
        }
        (upserts, deletes)
    }

    fn is_encodable_entry(&self, path: &str) -> bool {
        let Some(entry) = self.entries.get(path) else {
            return false;
        };
        match &entry.light {
            LightOutcome::Checked(_) => self.facts.contains_key(path),
            LightOutcome::Unchecked(_) => false,
            LightOutcome::Unsupported(_) | LightOutcome::Skipped(_) => true,
        }
    }
}
