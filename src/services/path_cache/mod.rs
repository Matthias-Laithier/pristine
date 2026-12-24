mod fingerprint;
mod store;

#[cfg(test)]
mod tests;

use std::fs;
use std::path::{Path, PathBuf};

use crate::reports::findings::Finding;
use crate::services::outcome_cache::{binary_toolchain_fingerprint, cache_directory};

use self::fingerprint::{FingerprintResult, compute_fingerprint, is_racy};
use self::store::{
    CACHE_VERSION, StoredPathChecks, current_time_ns, partitioned_store_name, read_record, write_record,
};

#[derive(Debug)]
pub struct PathCheckCache {
    cache_directory: PathBuf,
    store_path: PathBuf,
    fingerprint: FingerprintResult,
}

impl PathCheckCache {
    pub fn open(target_root: &Path, files: &[String], check_ids: &[&str]) -> Option<Self> {
        let directory = cache_directory(target_root);
        let cwd = std::env::current_dir().unwrap_or_else(|_| target_root.to_path_buf());
        Self::assemble(
            target_root,
            &cwd,
            directory,
            &binary_toolchain_fingerprint(),
            files,
            check_ids,
        )
    }

    #[cfg(test)]
    pub(crate) fn with_context(
        target_root: &Path,
        cwd: &Path,
        cache_directory: PathBuf,
        toolchain: &str,
        files: &[String],
        check_ids: &[&str],
    ) -> Option<Self> {
        Self::assemble(target_root, cwd, cache_directory, toolchain, files, check_ids)
    }

    fn assemble(
        target_root: &Path,
        cwd: &Path,
        cache_directory: PathBuf,
        toolchain: &str,
        files: &[String],
        check_ids: &[&str],
    ) -> Option<Self> {
        let canonical_root = fs::canonicalize(target_root).unwrap_or_else(|_| target_root.to_path_buf());
        let canonical_cwd = fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
        let fingerprint = compute_fingerprint(toolchain, &canonical_cwd, &canonical_root, files, check_ids)?;
        let store_path = cache_directory.join(partitioned_store_name(&canonical_cwd, &canonical_root));
        Some(Self {
            cache_directory,
            store_path,
            fingerprint,
        })
    }

    pub fn load(&self) -> Option<Vec<Finding>> {
        self.load_at(current_time_ns())
    }

    pub(crate) fn load_at(&self, now_ns: i64) -> Option<Vec<Finding>> {
        let record = read_record(&self.store_path)?;
        if record.fingerprint != self.fingerprint.digest {
            return None;
        }
        if is_racy(self.fingerprint.max_timestamp_ns, record.saved_at_ns, now_ns) {
            return None;
        }
        Some(record.findings)
    }

    pub fn save(&self, findings: &[Finding]) -> bool {
        self.save_at(findings, current_time_ns())
    }

    pub(crate) fn save_at(&self, findings: &[Finding], saved_at_ns: i64) -> bool {
        let record = StoredPathChecks {
            version: CACHE_VERSION,
            fingerprint: self.fingerprint.digest,
            saved_at_ns,
            findings: findings.to_vec(),
        };
        write_record(&self.cache_directory, &self.store_path, &record).is_ok()
    }

    pub fn store_path(&self) -> &Path {
        &self.store_path
    }
}
