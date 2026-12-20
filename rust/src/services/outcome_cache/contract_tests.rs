use std::fs;
use std::path::Path;

use crate::reports::outcomes::{CheckedOutcome, Outcome};
use crate::services::outcome_cache::OutcomeCache;
use crate::services::test_support::TestDirectory;

fn opened(root: &Path) -> OutcomeCache {
    OutcomeCache::with_cwd_and_fingerprint(root, root, root.join("cache"), "toolchain-a")
}

fn checked() -> Outcome {
    Outcome::checked(CheckedOutcome::new(Vec::new()))
}

#[test]
fn batch_lookup_invalidates_only_subtree_affected_by_contract_change() {
    let directory = TestDirectory::new("pristine-cache-contract-batch");
    let root = directory.path();
    fs::create_dir_all(root.join("pkg_a/nested")).unwrap();
    fs::create_dir_all(root.join("pkg_b")).unwrap();
    fs::write(root.join("pkg_a/nested/mod.py"), "VALUE = 1\n").unwrap();
    fs::write(root.join("pkg_b/mod.py"), "VALUE = 2\n").unwrap();
    let paths = vec!["pkg_a/nested/mod.py".to_string(), "pkg_b/mod.py".to_string()];

    let mut cache = opened(root);
    for path in &paths {
        assert!(cache.insert(path, checked()));
    }
    assert!(cache.save());

    let warm = opened(root);
    let (hits, misses) = warm.lookup_fast_batch(&paths);
    assert_eq!(hits.len(), 2);
    assert!(misses.is_empty());

    fs::write(root.join("pkg_a/pristine.toml"), "exclude = [\"ignored/**\"]\n").unwrap();
    let after_edit = opened(root);
    let (hits, misses) = after_edit.lookup_fast_batch(&paths);
    assert_eq!(misses, vec!["pkg_a/nested/mod.py".to_string()]);
    assert_eq!(hits.get("pkg_b/mod.py"), Some(&checked()));

    let (light_hits, light_misses) = after_edit.lookup_fast_light_batch(&paths);
    assert_eq!(light_misses, vec!["pkg_a/nested/mod.py".to_string()]);
    assert_eq!(light_hits.get("pkg_b/mod.py"), Some(&checked()));
}

#[cfg(unix)]
#[test]
fn batch_lookup_tracks_contract_changes_across_symlinked_files_and_dirs() {
    let directory = TestDirectory::new("pristine-cache-contract-symlink");
    let root = directory.path();
    fs::create_dir_all(root.join("real_target/sub")).unwrap();
    fs::create_dir_all(root.join("links")).unwrap();
    fs::write(root.join("real_target/item.py"), "VALUE = 1\n").unwrap();
    fs::write(root.join("real_target/sub/item.py"), "VALUE = 2\n").unwrap();
    std::os::unix::fs::symlink(root.join("real_target/item.py"), root.join("links/file_link.py")).unwrap();
    std::os::unix::fs::symlink(root.join("real_target"), root.join("links/dir_link")).unwrap();

    let paths = vec![
        "links/file_link.py".to_string(),
        "links/dir_link/sub/item.py".to_string(),
    ];
    let mut cache = opened(root);
    for path in &paths {
        assert!(cache.insert(path, checked()));
    }
    assert!(cache.save());

    let warm = opened(root);
    let (hits, misses) = warm.lookup_fast_batch(&paths);
    assert_eq!(hits.len(), 2);
    assert!(misses.is_empty());

    fs::write(root.join("real_target/pristine.toml"), "exclude = [\"x/**\"]\n").unwrap();
    let after_edit = opened(root);
    let (hits, misses) = after_edit.lookup_fast_batch(&paths);
    assert!(hits.is_empty());
    assert_eq!(misses, paths);
}

#[test]
fn content_validation_covers_empty_medium_and_large_files() {
    let directory = TestDirectory::new("pristine-cache-content-sizes");
    let root = directory.path();
    let payloads = [
        ("empty.py", Vec::new()),
        ("small.py", vec![b'a'; 128]),
        ("medium.py", vec![b'b'; 12_000]),
        ("large.py", vec![b'c'; 80_000]),
    ];
    let mut cache = opened(root);
    let mut paths = Vec::new();
    for (name, bytes) in &payloads {
        fs::write(root.join(name), bytes).unwrap();
        assert!(cache.insert(name, checked()));
        paths.push((*name).to_string());
    }
    assert!(cache.save());

    let mut reopened = opened(root);
    let (hits, misses) = reopened.lookup_fast_batch(&paths);
    assert_eq!(hits.len(), 4);
    assert!(misses.is_empty());

    for name in ["empty.py", "medium.py", "large.py"] {
        reopened.entries.get_mut(name).unwrap().key.content_hash[0] ^= 0xff;
    }
    let (hits, misses) = reopened.lookup_fast_batch(&paths);
    assert_eq!(hits.len(), 1);
    assert!(hits.contains_key("small.py"));
    assert_eq!(misses.len(), 3);
}

#[test]
fn repeated_saves_update_store_signature_and_still_merge_external_writes() {
    let directory = TestDirectory::new("pristine-cache-repeated-save");
    let root = directory.path();
    for name in ["a.py", "b.py", "c.py"] {
        fs::write(root.join(name), format!("NAME = '{name}'\n")).unwrap();
    }

    let mut writer_a = opened(root);
    assert!(writer_a.insert("a.py", checked()));
    assert!(writer_a.save());
    assert!(writer_a.insert("b.py", checked()));
    assert!(writer_a.save());

    let mut writer_b = opened(root);
    assert!(writer_b.insert("c.py", checked()));
    assert!(writer_b.save());

    fs::write(root.join("a.py"), "NAME = 'a_v2'\n").unwrap();
    assert!(writer_a.insert("a.py", checked()));
    assert!(writer_a.save());

    let reopened = opened(root);
    assert_eq!(reopened.len(), 3);
    assert_eq!(reopened.lookup_fast("a.py"), Some(checked()));
    assert_eq!(reopened.lookup_fast("b.py"), Some(checked()));
    assert_eq!(reopened.lookup_fast("c.py"), Some(checked()));
}
