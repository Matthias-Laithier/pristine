use std::fs;
use std::path::{Path, PathBuf};

use rustc_hash::{FxHashMap, FxHashSet};

use crate::services::outcome_cache::compact::encode_delta;
use crate::services::outcome_cache::store::{DELTA_BYTE_LIMIT, delta_store_path, store_signature};
use crate::services::test_support::TestDirectory;

use super::delta_tests::{checked_with_fact, opened, seed_files};

fn seed_with_delta(root: &Path) -> (PathBuf, PathBuf, Vec<u8>) {
    let (seeded, _) = seed_files(root, 20);
    let base_path = seeded.store_path().to_path_buf();
    let delta_path = delta_store_path(&base_path);
    fs::write(root.join("file-0.py"), "VALUE = 999\n").unwrap();
    let mut cache = opened(root, "toolchain-a");
    assert!(cache.insert("file-0.py", checked_with_fact("file-0.py", "v2")));
    assert!(cache.save());
    let valid_delta = fs::read(&delta_path).unwrap();
    (base_path, delta_path, valid_delta)
}

#[test]
fn corrupt_truncated_and_oversized_deltas_invalidate_whole_cache() {
    let directory = TestDirectory::new("pristine-cache-delta-corrupt");
    let root = directory.path();
    let (_, delta_path, valid_delta) = seed_with_delta(root);
    let mut trailing = valid_delta.clone();
    trailing.extend_from_slice(b"junk");

    for bad in [
        Vec::new(),
        b"not bincode".to_vec(),
        valid_delta[..valid_delta.len() - 1].to_vec(),
        trailing,
        vec![0u8; DELTA_BYTE_LIMIT as usize + 1],
    ] {
        fs::write(&delta_path, bad).unwrap();
        let reopened = opened(root, "toolchain-a");
        assert!(reopened.is_empty());
        assert_eq!(reopened.lookup("file-0.py"), None);
        assert_eq!(reopened.lookup("file-1.py"), None);
    }
}

#[test]
fn mismatched_generation_or_missing_base_invalidates_cache_until_replaced() {
    let directory = TestDirectory::new("pristine-cache-delta-mismatch");
    let root = directory.path();
    let (base_path, delta_path, valid_delta) = seed_with_delta(root);

    let other_dir = TestDirectory::new("pristine-cache-delta-other-gen");
    let (other_seeded, _) = seed_files(other_dir.path(), 20);
    fs::copy(other_seeded.store_path(), &base_path).unwrap();
    assert!(opened(root, "toolchain-a").is_empty());

    fs::write(&delta_path, &valid_delta).unwrap();
    fs::remove_file(&base_path).unwrap();
    assert!(opened(root, "toolchain-a").is_empty());

    let mut replacement = opened(root, "toolchain-a");
    assert!(replacement.insert("file-0.py", checked_with_fact("file-0.py", "v3")));
    assert!(replacement.save());
    assert!(!delta_path.exists());
    assert_eq!(
        opened(root, "toolchain-a").lookup("file-0.py"),
        Some(checked_with_fact("file-0.py", "v3"))
    );
}

#[test]
fn corrupt_delta_on_disk_during_save_falls_back_to_compaction() {
    let directory = TestDirectory::new("pristine-cache-delta-corrupt-save");
    let root = directory.path();
    let (seeded, _) = seed_files(root, 20);
    let base_path = seeded.store_path().to_path_buf();
    let delta_path = delta_store_path(&base_path);
    let base_before = store_signature(&base_path).unwrap();

    let mut writer = opened(root, "toolchain-a");
    fs::write(&delta_path, b"corrupt delta").unwrap();
    fs::write(root.join("file-0.py"), "VALUE = 900\n").unwrap();
    let updated = checked_with_fact("file-0.py", "recovered_v2");
    assert!(writer.insert("file-0.py", updated.clone()));
    assert!(writer.save());

    assert_ne!(store_signature(&base_path), Some(base_before));
    assert!(!delta_path.exists());
    let reopened = opened(root, "toolchain-a");
    assert_eq!(reopened.len(), 20);
    assert_eq!(reopened.lookup("file-0.py"), Some(updated));
}

#[test]
fn deleted_delta_on_disk_during_save_falls_back_to_compaction() {
    let directory = TestDirectory::new("pristine-cache-delta-deleted-save");
    let root = directory.path();
    let (base_path, delta_path, _) = seed_with_delta(root);
    let base_before = store_signature(&base_path).unwrap();

    let mut writer = opened(root, "toolchain-a");
    fs::remove_file(&delta_path).unwrap();
    fs::write(root.join("file-1.py"), "VALUE = 800\n").unwrap();
    let updated = checked_with_fact("file-1.py", "file1_v2");
    assert!(writer.insert("file-1.py", updated.clone()));
    assert!(writer.save());

    assert_ne!(store_signature(&base_path), Some(base_before));
    assert!(!delta_path.exists());
    let reopened = opened(root, "toolchain-a");
    assert_eq!(reopened.lookup("file-0.py"), Some(checked_with_fact("file-0.py", "v2")));
    assert_eq!(reopened.lookup("file-1.py"), Some(updated));
}

#[test]
fn encode_delta_rejects_missing_upsert_key_instead_of_skipping() {
    let entries = FxHashMap::default();
    let facts = FxHashMap::default();
    let mut upserts = FxHashSet::default();
    upserts.insert("missing.py".to_string());
    let deletes = FxHashSet::default();
    assert!(
        encode_delta(
            &entries,
            &facts,
            &upserts,
            &deletes,
            "toolchain-a",
            [1u8; 16],
            DELTA_BYTE_LIMIT
        )
        .is_none()
    );
}
