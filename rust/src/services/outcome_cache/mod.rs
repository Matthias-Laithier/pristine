mod compact;
mod entries;
mod insertion;
mod lookup;
mod path_findings;
mod stats;
mod store;

#[cfg(test)]
mod directory_tests;

#[cfg(test)]
mod stat_tests;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod two_tier_tests;

pub use entries::{CacheEntry, CacheKey, CheckedFacts, FactsMap, LightOutcome, StatSignature};
pub use store::{
    CACHE_DIRECTORY, ENTRY_LIMIT, STORE_LIMIT_IN_BYTES, STORE_NAME, STORE_VERSION, cache_directory,
    cache_directory_with_override,
};

use std::borrow::Cow;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;

use rustc_hash::FxHashMap;

use self::stats::{Located, relative_key};
use self::store::FACTS_STORE_NAME;

const PARALLEL_MINIMUM: usize = 128;

#[derive(Debug)]
pub struct OutcomeCache {
    repository_root: PathBuf,
    cache_directory: PathBuf,
    toolchain_fingerprint: String,
    working_directory: Option<WorkingDirectory>,
    entries: FxHashMap<String, CacheEntry>,
    facts: OnceLock<FactsMap>,
    dirty: bool,
}

#[derive(Debug)]
struct WorkingDirectory {
    prefix: String,
    base: PathBuf,
}

impl OutcomeCache {
    pub fn open(repository_root: impl Into<PathBuf>) -> Self {
        let repository_root = repository_root.into();
        let directory = cache_directory(&repository_root);
        Self::assemble(repository_root, directory, binary_toolchain_fingerprint())
    }

    pub fn with_fingerprint(
        repository_root: impl Into<PathBuf>,
        cache_directory: impl Into<PathBuf>,
        toolchain_fingerprint: impl Into<String>,
    ) -> Self {
        Self::assemble(repository_root.into(), cache_directory.into(), toolchain_fingerprint)
    }

    fn assemble(repository_root: PathBuf, cache_directory: PathBuf, toolchain_fingerprint: impl Into<String>) -> Self {
        let toolchain_fingerprint = toolchain_fingerprint.into();
        let entries = compact::read_entries(&cache_directory, &toolchain_fingerprint)
            .filter(|_| store::facts_tier_present(&cache_directory))
            .unwrap_or_default();
        Self {
            working_directory: WorkingDirectory::detect(&repository_root),
            repository_root,
            cache_directory,
            toolchain_fingerprint,
            entries,
            facts: OnceLock::new(),
            dirty: false,
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn cache_directory(&self) -> &Path {
        &self.cache_directory
    }

    fn store_path(&self) -> PathBuf {
        self.cache_directory.join(STORE_NAME)
    }

    fn facts_path(&self) -> PathBuf {
        self.cache_directory.join(FACTS_STORE_NAME)
    }

    fn facts(&self) -> &FactsMap {
        self.facts.get_or_init(|| self.load_facts())
    }

    fn load_facts(&self) -> FactsMap {
        lookup::read_facts(&self.cache_directory, &self.toolchain_fingerprint, &self.entries)
    }

    fn take_facts(&mut self) -> FactsMap {
        self.facts.take().unwrap_or_else(|| self.load_facts())
    }

    fn replace_facts(&mut self, facts: FactsMap) {
        let loaded = OnceLock::new();
        let _ = loaded.set(facts);
        self.facts = loaded;
    }

    fn stat_base(&self) -> &Path {
        match &self.working_directory {
            Some(directory) => &directory.base,
            None => &self.repository_root,
        }
    }

    fn locate<'a>(&'a self, path: &'a str) -> Option<Located<'a>> {
        if Path::new(path).is_absolute() {
            let relative = Path::new(path).strip_prefix(&self.repository_root).ok()?.to_str()?;
            return Some(Located::root(relative_key(relative)?, path, &self.repository_root));
        }
        let relative = relative_key(path)?;
        match &self.working_directory {
            Some(directory) if !directory.holds(relative) => Some(Located {
                key: Cow::Owned(format!("{}/{}", directory.prefix, relative)),
                source: path,
                base: &directory.base,
            }),
            _ => Some(Located::root(relative, path, &self.repository_root)),
        }
    }
}

impl WorkingDirectory {
    fn detect(repository_root: &Path) -> Option<Self> {
        let current = fs::canonicalize(std::env::current_dir().ok()?).ok()?;
        let root = fs::canonicalize(repository_root).ok()?;
        let mut parts: Vec<&str> = Vec::new();
        for component in current.strip_prefix(&root).ok()?.components() {
            let Component::Normal(text) = component else {
                return None;
            };
            parts.push(text.to_str()?);
        }
        if parts.is_empty() {
            return None;
        }
        Some(Self {
            prefix: parts.join("/"),
            base: current,
        })
    }

    fn holds(&self, path: &str) -> bool {
        path.strip_prefix(&self.prefix)
            .is_some_and(|rest| rest.starts_with('/'))
    }
}

pub fn binary_toolchain_fingerprint() -> String {
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"pristine-outcome-cache-v1\0");
    hasher.update(env!("CARGO_PKG_NAME").as_bytes());
    hasher.update(b"\0");
    hasher.update(env!("CARGO_PKG_VERSION").as_bytes());
    hasher.update(b"\0");
    hasher.update(std::env::consts::OS.as_bytes());
    hasher.update(b"\0");
    hasher.update(std::env::consts::ARCH.as_bytes());
    if let Ok(path) = std::env::current_exe() {
        hasher.update(b"\0binary\0");
        hasher.update(path.to_string_lossy().as_bytes());
        if let Ok(metadata) = fs::metadata(&path) {
            stats::hash_stat(&mut hasher, StatSignature::from_metadata(&metadata));
        }
    }
    hasher.finalize().to_hex().to_string()
}
