use std::fs;
use std::io::Read;
use std::path::Path;

use serde::Serialize;

use crate::files::paths::with_discovered_file_stats;
use crate::reports::outcomes::Outcome;

use super::OutcomeCache;
use super::entries::{CacheEntry, CacheKey, CheckedFacts, FactsMap, StatSignature, split};
use super::stats::Located;
use super::store::{ENTRY_LIMIT, STORE_VERSION, ensure_gitignore, write_store};

impl OutcomeCache {
    pub fn insert_with_bytes(&mut self, path: &str, bytes: &[u8], outcome: Outcome) -> bool {
        self.insert_digest(path, blake3::hash(bytes).into(), outcome)
    }

    pub(crate) fn insert_digest(&mut self, path: &str, digest: [u8; 32], outcome: Outcome) -> bool {
        let Some(located) = self.locate(path) else {
            return false;
        };
        let Some(signature) = with_discovered_file_stats(|cached_stats| located.signature(cached_stats)) else {
            return false;
        };
        let key = self.key(located.key.into_owned(), signature, digest);
        key.is_some_and(|key| self.record(key, outcome))
    }

    pub fn insert_with_signature(
        &mut self,
        path: &str,
        bytes: &[u8],
        signature: StatSignature,
        outcome: Outcome,
    ) -> bool {
        let Some(located) = self.locate(path) else {
            return false;
        };
        let key = self.key(located.key.into_owned(), signature, blake3::hash(bytes).into());
        key.is_some_and(|key| self.record(key, outcome))
    }

    pub fn insert(&mut self, path: &str, outcome: Outcome) -> bool {
        let Some(located) = self.locate(path) else {
            return false;
        };
        let Some(key) = self.file_key(&located) else {
            return false;
        };
        self.record(key, outcome)
    }

    pub fn save(&mut self) -> bool {
        if !self.dirty {
            return true;
        }
        let facts = self.kept_facts();
        let written = self.write_all(&facts);
        self.replace_facts(facts);
        if written.is_ok() {
            self.dirty = false;
        }
        written.is_ok()
    }

    pub(super) fn file_key(&self, located: &Located<'_>) -> Option<CacheKey> {
        let path = located.key.as_ref();
        let mut file = fs::File::open(self.repository_root.join(path)).ok()?;
        let before = file.metadata().ok()?;
        if !before.is_file() {
            return None;
        }
        let content_hash = hash_file(&mut file)?;
        let after = file.metadata().ok()?;
        let signature = StatSignature::from_metadata(&before);
        if signature != StatSignature::from_metadata(&after) {
            return None;
        }
        self.key(path.to_string(), signature, content_hash)
    }

    pub(super) fn contract_hash(&self, path: &str) -> Option<[u8; 32]> {
        let contract = crate::contract::load_contract(Some(&self.repository_root.join(path))).ok()?;
        Some(blake3::hash(&bincode::serialize(&contract).ok()?).into())
    }

    fn key(&self, path: String, signature: StatSignature, content_hash: [u8; 32]) -> Option<CacheKey> {
        Some(CacheKey {
            contract_hash: self.contract_hash(&path)?,
            path,
            signature,
            content_hash,
            toolchain_fingerprint: self.toolchain_fingerprint.clone(),
        })
    }

    fn record(&mut self, key: CacheKey, outcome: Outcome) -> bool {
        if matches!(&outcome, Outcome::Unchecked(_)) {
            return false;
        }
        let (light, facts) = split(outcome);
        self.store(CacheEntry { key, light }, facts);
        true
    }

    fn store(&mut self, entry: CacheEntry, facts: Option<CheckedFacts>) {
        let path = entry.key.path.clone();
        self.evict_one(&path);
        let mut recorded = self.take_facts();
        record_facts(&mut recorded, &path, facts);
        self.replace_facts(recorded);
        self.entries.insert(path, entry);
        self.dirty = true;
    }

    fn evict_one(&mut self, path: &str) {
        if self.entries.len() >= ENTRY_LIMIT
            && !self.entries.contains_key(path)
            && let Some(evicted) = self.entries.keys().next().cloned()
        {
            self.entries.remove(&evicted);
        }
    }

    fn kept_facts(&mut self) -> FactsMap {
        let mut facts = self.take_facts();
        facts.retain(|path, _| self.entries.contains_key(path));
        facts
    }

    fn write_all(&self, facts: &FactsMap) -> std::io::Result<()> {
        fs::create_dir_all(&self.cache_directory)?;
        ensure_gitignore(&self.cache_directory)?;
        write_facts(&self.facts_path(), facts, &self.toolchain_fingerprint)?;
        super::compact::write_entries(&self.store_path(), &self.entries, &self.toolchain_fingerprint)
    }
}

fn record_facts(recorded: &mut FactsMap, path: &str, facts: Option<CheckedFacts>) {
    match facts {
        Some(facts) => {
            recorded.insert(path.to_string(), facts);
        }
        None => {
            recorded.remove(path);
        }
    }
}

fn hash_file(file: &mut fs::File) -> Option<[u8; 32]> {
    let mut hasher = blake3::Hasher::new();
    let mut buffer = [0u8; 65_536];
    loop {
        match file.read(&mut buffer) {
            Ok(0) => return Some(hasher.finalize().into()),
            Ok(count) => {
                hasher.update(&buffer[..count]);
            }
            Err(_) => return None,
        }
    }
}

#[derive(Serialize)]
struct FactsStoreRef<'a> {
    version: u32,
    toolchain_fingerprint: &'a str,
    entries: &'a FactsMap,
}

fn write_facts(path: &Path, facts: &FactsMap, fingerprint: &str) -> std::io::Result<()> {
    let store = FactsStoreRef {
        version: STORE_VERSION,
        toolchain_fingerprint: fingerprint,
        entries: facts,
    };
    write_store(path, &store)
}
