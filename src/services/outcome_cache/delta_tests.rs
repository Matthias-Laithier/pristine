use std::fs;
use std::path::Path;

use crate::reports::findings::{Finding, Severity};
use crate::reports::outcomes::{CheckedOutcome, Outcome};
use crate::services::outcome_cache::OutcomeCache;
use crate::services::outcome_cache::store::{delta_store_path, store_signature};
use crate::services::test_support::TestDirectory;

pub(super) fn opened(root: &Path, fingerprint: &str) -> OutcomeCache {
    OutcomeCache::with_cwd_and_fingerprint(root, root, root.join("cache"), fingerprint)
}

pub(super) fn checked_with_fact(path: &str, import_name: &str) -> Outcome {
    let mut outcome = CheckedOutcome::new(vec![Finding::code(path, 1, "STR-1", Severity::Warning, "too long")]);
    outcome.script_specs.push((import_name.to_string(), 1));
    Outcome::checked(outcome)
}

pub(super) fn seed_files(root: &Path, count: usize) -> (OutcomeCache, Vec<String>) {
    let mut cache = opened(root, "toolchain-a");
    let mut paths = Vec::with_capacity(count);
    for index in 0..count {
        let name = format!("file-{index}.py");
        fs::write(root.join(&name), format!("VALUE = {index}\n")).unwrap();
        assert!(cache.insert(&name, checked_with_fact(&name, &format!("mod_{index}"))));
        paths.push(name);
    }
    assert!(cache.save());
    (cache, paths)
}

#[test]
fn small_edit_writes_bounded_delta_without_rewriting_base_store() {
    let directory = TestDirectory::new("pristine-cache-delta-bytes");
    let root = directory.path();
    let (seeded, paths) = seed_files(root, 500);
    let base_path = seeded.store_path().to_path_buf();
    let delta_path = delta_store_path(&base_path);
    assert!(!delta_path.exists());

    let base_before = store_signature(&base_path).unwrap();
    assert!(base_before.size > 50_000, "expected substantial base store");

    fs::write(root.join("file-42.py"), "VALUE = 42_000\n").unwrap();
    let mut incremental = opened(root, "toolchain-a");
    let updated = checked_with_fact("file-42.py", "mod_42_v2");
    assert!(incremental.insert("file-42.py", updated.clone()));
    assert!(incremental.save());

    assert_eq!(store_signature(&base_path), Some(base_before));
    let delta_bytes = fs::metadata(&delta_path).unwrap().len();
    assert!(delta_bytes > 0 && delta_bytes < 4_096, "delta took {delta_bytes} bytes");
    assert!(delta_bytes * 20 < base_before.size);

    let reopened = opened(root, "toolchain-a");
    let (hits, misses) = reopened.lookup_fast_batch(&paths);
    assert!(misses.is_empty());
    assert_eq!(hits.len(), 500);
    assert_eq!(hits.get("file-42.py"), Some(&updated));
    assert_eq!(hits.get("file-0.py"), Some(&checked_with_fact("file-0.py", "mod_0")));
}

#[test]
fn sequential_delta_edits_deletes_recreation_and_fact_drops_preserve_parity() {
    let directory = TestDirectory::new("pristine-cache-delta-seq");
    let root = directory.path();
    let (seeded, _) = seed_files(root, 20);
    let base_path = seeded.store_path().to_path_buf();
    let base_before = store_signature(&base_path).unwrap();

    fs::remove_file(root.join("file-3.py")).unwrap();
    fs::write(root.join("file-4.py"), "VALUE = 400\n").unwrap();
    let mut first = opened(root, "toolchain-a");
    assert!(first.insert("file-4.py", Outcome::Unsupported("no grammar".to_string())));
    assert!(first.save());
    assert_eq!(store_signature(&base_path), Some(base_before));

    let after_first = opened(root, "toolchain-a");
    assert_eq!(after_first.len(), 19);
    assert_eq!(after_first.lookup("file-3.py"), None);
    assert!(!after_first.facts.contains_key("file-4.py"));
    assert_eq!(
        after_first.lookup("file-4.py"),
        Some(Outcome::Unsupported("no grammar".to_string()))
    );

    fs::write(root.join("file-3.py"), "VALUE = 300\n").unwrap();
    let mut second = opened(root, "toolchain-a");
    let recreated = checked_with_fact("file-3.py", "mod_3_v2");
    assert!(second.insert("file-3.py", recreated.clone()));
    assert!(second.save());
    assert_eq!(store_signature(&base_path), Some(base_before));
    assert_eq!(opened(root, "toolchain-a").lookup("file-3.py"), Some(recreated));
}

#[test]
fn delta_compacts_into_base_when_ratio_exceeded_and_cleans_up_delta_file() {
    let directory = TestDirectory::new("pristine-cache-delta-compact");
    let root = directory.path();
    let (seeded, paths) = seed_files(root, 16);
    let base_path = seeded.store_path().to_path_buf();
    let delta_path = delta_store_path(&base_path);
    let base_before = store_signature(&base_path).unwrap();

    let mut cache = opened(root, "toolchain-a");
    for index in 0..5 {
        let name = format!("file-{index}.py");
        fs::write(root.join(&name), format!("VALUE = {}\n", index + 100)).unwrap();
        assert!(cache.insert(&name, checked_with_fact(&name, &format!("mod_{index}_v2"))));
    }
    assert!(cache.save());

    assert_ne!(store_signature(&base_path), Some(base_before));
    assert!(!delta_path.exists());
    let reopened = opened(root, "toolchain-a");
    let (hits, misses) = reopened.lookup_fast_batch(&paths);
    assert!(misses.is_empty());
    assert_eq!(hits.len(), 16);
    assert_eq!(hits.get("file-4.py"), Some(&checked_with_fact("file-4.py", "mod_4_v2")));
}

#[test]
fn concurrent_delta_writers_preserve_both_updates_without_rewriting_base() {
    let directory = TestDirectory::new("pristine-cache-delta-concurrent");
    let root = directory.path();
    let (seeded, _) = seed_files(root, 20);
    let base_path = seeded.store_path().to_path_buf();
    let base_before = store_signature(&base_path).unwrap();

    let mut writer_a = opened(root, "toolchain-a");
    let mut writer_b = opened(root, "toolchain-a");
    fs::write(root.join("file-1.py"), "VALUE = 111\n").unwrap();
    assert!(writer_b.insert("file-1.py", checked_with_fact("file-1.py", "b_v2")));
    assert!(writer_b.save());

    fs::write(root.join("file-0.py"), "VALUE = 222\n").unwrap();
    fs::remove_file(root.join("file-2.py")).unwrap();
    assert!(writer_a.insert("file-0.py", checked_with_fact("file-0.py", "a_v2")));
    assert!(writer_a.save());
    assert_eq!(store_signature(&base_path), Some(base_before));

    let reopened = opened(root, "toolchain-a");
    assert_eq!(reopened.len(), 19);
    assert_eq!(
        reopened.lookup("file-0.py"),
        Some(checked_with_fact("file-0.py", "a_v2"))
    );
    assert_eq!(
        reopened.lookup("file-1.py"),
        Some(checked_with_fact("file-1.py", "b_v2"))
    );
    assert_eq!(reopened.lookup("file-2.py"), None);
}

#[test]
fn concurrent_compaction_and_small_writer_preserve_all_updates() {
    let directory = TestDirectory::new("pristine-cache-delta-compact-race");
    let root = directory.path();
    seed_files(root, 20);

    let mut stale_writer = opened(root, "toolchain-a");
    let mut compactor = opened(root, "toolchain-a");
    for index in 5..12 {
        let name = format!("file-{index}.py");
        fs::write(root.join(&name), format!("VALUE = {}\n", index + 500)).unwrap();
        assert!(compactor.insert(&name, checked_with_fact(&name, &format!("c_{index}"))));
    }
    assert!(compactor.save());

    fs::write(root.join("file-3.py"), "VALUE = 333\n").unwrap();
    assert!(stale_writer.insert("file-3.py", checked_with_fact("file-3.py", "stale_v2")));
    assert!(stale_writer.save());

    let reopened = opened(root, "toolchain-a");
    assert_eq!(
        reopened.lookup("file-3.py"),
        Some(checked_with_fact("file-3.py", "stale_v2"))
    );
    assert_eq!(
        reopened.lookup("file-11.py"),
        Some(checked_with_fact("file-11.py", "c_11"))
    );
}
