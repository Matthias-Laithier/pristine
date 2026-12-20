use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use crate::files::classification::BINARY_SNIFF_BYTES;
use crate::reports::findings::{Finding, Severity};
use crate::reports::outcomes::{CheckedOutcome, Outcome};
use crate::services::outcome_cache::{CACHE_DIRECTORY, OutcomeCache, cache_directory_with_override};
use crate::services::test_support::TestDirectory;

fn checked() -> Outcome {
    Outcome::checked(CheckedOutcome::new(Vec::new()))
}

fn checked_with_fact(path: &str, import_name: &str) -> Outcome {
    let mut outcome = CheckedOutcome::new(vec![Finding::code(path, 1, "STR-1", Severity::Warning, "too long")]);
    outcome.script_specs.push((import_name.to_string(), 1));
    Outcome::checked(outcome)
}

fn opened(root: &Path, fingerprint: &str) -> OutcomeCache {
    OutcomeCache::with_cwd_and_fingerprint(root, root, root.join("cache"), fingerprint)
}

#[test]
fn bincode_round_trip_reuses_deterministic_outcomes_only() {
    let directory = TestDirectory::new("pristine-outcome-cache-test");
    let root = directory.path();
    for name in ["app.py", "notes.md", "data.bin"] {
        fs::write(root.join(name), name).unwrap();
    }
    let outcomes = vec![
        ("app.py", checked()),
        ("notes.md", Outcome::Skipped("prose".to_string())),
        ("data.bin", Outcome::Unsupported("no grammar".to_string())),
    ];
    let mut cache = opened(root, "toolchain-a");
    for (path, outcome) in &outcomes {
        assert!(cache.insert(path, outcome.clone()));
    }
    assert!(!cache.insert("app.py", Outcome::Unchecked("crash".to_string())));
    assert!(cache.save());
    assert_eq!(fs::read(root.join("cache/.gitignore")).unwrap(), b"*\n");

    let reopened = opened(root, "toolchain-a");
    assert_eq!(reopened.len(), 3);
    for (path, outcome) in outcomes {
        assert_eq!(reopened.lookup(path), Some(outcome));
    }
    let entries = fs::read_dir(root.join("cache")).unwrap();
    assert!(
        !entries
            .map(|entry| entry.unwrap())
            .any(|entry| entry.file_name().to_string_lossy().ends_with(".tmp"))
    );
}

#[test]
fn stat_and_content_hash_validate_racy_writes_including_head_only_files() {
    let directory = TestDirectory::new("pristine-outcome-cache-racy");
    let root = directory.path();
    let app = root.join("app.py");
    let blob = root.join("blob.bin");
    fs::write(&app, "VALUE = 1\n").unwrap();
    let big_a = vec![b'A'; BINARY_SNIFF_BYTES + 256];
    let mut big_b = big_a.clone();
    big_b[0] = b'B';
    fs::write(&blob, &big_a).unwrap();

    let mut cache = opened(root, "toolchain-a");
    assert!(cache.insert("app.py", checked()));
    let head_only = Outcome::Unsupported("no grammar".to_string());
    assert!(cache.insert_with_bytes("blob.bin", &big_a[..BINARY_SNIFF_BYTES], head_only.clone()));
    assert!(cache.save());

    let mut reopened = opened(root, "toolchain-a");
    assert_eq!(reopened.lookup_fast("app.py"), Some(checked()));
    assert_eq!(reopened.lookup_fast("blob.bin"), Some(head_only));

    reopened.entries.get_mut("app.py").unwrap().key.content_hash[0] ^= 0xff;
    reopened.entries.get_mut("blob.bin").unwrap().key.content_hash[0] ^= 0xff;
    assert_eq!(reopened.lookup_fast("app.py"), None);
    assert_eq!(reopened.lookup_fast("blob.bin"), None);
}

#[test]
fn corrupt_and_truncated_stores_are_misses_and_can_be_replaced() {
    let directory = TestDirectory::new("pristine-outcome-cache-test");
    let root = directory.path();
    fs::write(root.join("app.py"), "VALUE = 1\n").unwrap();
    let mut cache = opened(root, "toolchain-a");
    assert!(cache.insert("app.py", checked()));
    assert!(cache.save());
    let store = cache.store_path().to_path_buf();
    let valid = fs::read(&store).unwrap();
    let mut appended = valid.clone();
    appended.extend_from_slice(b"trailing garbage");
    for corruption in [
        Vec::new(),
        b"not bincode".to_vec(),
        vec![0; 64],
        valid[..valid.len() - 1].to_vec(),
        appended,
    ] {
        fs::write(&store, corruption).unwrap();
        let reopened = opened(root, "toolchain-a");
        assert!(reopened.is_empty());
        assert_eq!(reopened.lookup("app.py"), None);
    }
    let mut replacement = opened(root, "toolchain-a");
    assert!(replacement.insert("app.py", checked()));
    assert!(replacement.save());
    assert_eq!(opened(root, "toolchain-a").lookup("app.py"), Some(checked()));
}

#[test]
fn unwritable_cache_and_unsafe_paths_fall_back_without_panicking() {
    let directory = TestDirectory::new("pristine-outcome-cache-test");
    let root = directory.path();
    fs::write(root.join("app.py"), "VALUE = 1\n").unwrap();
    let blocked = root.join("blocked");
    fs::write(&blocked, "not a directory").unwrap();
    let mut cache = OutcomeCache::with_cwd_and_fingerprint(root, root, &blocked, "toolchain-a");
    assert_eq!(cache.lookup("app.py"), None);
    assert!(cache.insert("app.py", checked()));
    assert!(!cache.save());
    assert!(!cache.insert("../outside.py", checked()));
    assert_eq!(cache.lookup("/absolute.py"), None);
}

#[test]
fn cache_location_honors_override_and_repository_default() {
    let root = Path::new("/repository");
    assert_eq!(cache_directory_with_override(root, None), root.join(CACHE_DIRECTORY));
    assert_eq!(
        cache_directory_with_override(root, Some(OsString::from("/tmp/cache"))),
        PathBuf::from("/tmp/cache")
    );
    assert_eq!(
        cache_directory_with_override(root, Some(OsString::new())),
        root.join(CACHE_DIRECTORY)
    );
}

#[test]
fn five_hundred_file_save_and_load_round_trip_compactly() {
    let directory = TestDirectory::new("pristine-outcome-cache-test");
    let root = directory.path();
    let mut cache = opened(root, "toolchain-a");
    let mut paths = Vec::with_capacity(500);
    for index in 0..500 {
        let name = format!("file-{index}.py");
        fs::write(root.join(&name), format!("VALUE = {index}\n")).unwrap();
        assert!(cache.insert(&name, checked()));
        paths.push(name);
    }
    assert!(cache.save());
    let size = fs::metadata(cache.store_path()).unwrap().len();
    assert!(size < 160 * 1024, "500-file store took {size} bytes");

    let reopened = opened(root, "toolchain-a");
    assert_eq!(reopened.len(), 500);
    let (hits, misses) = reopened.lookup_fast_batch(&paths);
    assert!(misses.is_empty());
    assert_eq!(hits.len(), 500);
    assert_eq!(hits.get("file-0.py"), Some(&checked()));
    assert_eq!(hits.get("file-499.py"), Some(&checked()));
}

#[test]
fn concurrent_writers_preserve_updates_to_existing_keys_and_prune_deleted() {
    let directory = TestDirectory::new("pristine-outcome-cache-concurrent");
    let root = directory.path();
    fs::write(root.join("a.py"), "VALUE = 1\n").unwrap();
    fs::write(root.join("b.py"), "VALUE = 1\n").unwrap();
    fs::write(root.join("gone.py"), "VALUE = 1\n").unwrap();

    let mut initial = opened(root, "toolchain-a");
    assert!(initial.insert("a.py", checked_with_fact("a.py", "a_v1")));
    assert!(initial.insert("b.py", checked_with_fact("b.py", "b_v1")));
    assert!(initial.insert("gone.py", checked()));
    assert!(initial.save());

    let mut writer_a = opened(root, "toolchain-a");
    let mut writer_b = opened(root, "toolchain-a");
    fs::write(root.join("b.py"), "VALUE = 22\n").unwrap();
    assert!(writer_b.insert("b.py", checked_with_fact("b.py", "b_v2")));
    assert!(writer_b.save());

    fs::write(root.join("a.py"), "VALUE = 333\n").unwrap();
    fs::remove_file(root.join("gone.py")).unwrap();
    assert!(writer_a.insert("a.py", checked_with_fact("a.py", "a_v2")));
    assert!(writer_a.save());

    let reopened = opened(root, "toolchain-a");
    assert_eq!(reopened.len(), 2);
    assert_eq!(reopened.lookup("a.py"), Some(checked_with_fact("a.py", "a_v2")));
    assert_eq!(reopened.lookup("b.py"), Some(checked_with_fact("b.py", "b_v2")));
    assert_eq!(reopened.lookup("gone.py"), None);
}
