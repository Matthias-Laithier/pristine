use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crate::reports::outcomes::{CheckedOutcome, Outcome};
use crate::services::outcome_cache::{CACHE_DIRECTORY, OutcomeCache, STORE_NAME, cache_directory_with_override};

static DIRECTORY_ID: AtomicU64 = AtomicU64::new(0);

struct TestDirectory {
    path: PathBuf,
}

impl TestDirectory {
    fn new() -> Self {
        let identifier = DIRECTORY_ID.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "pristine-outcome-cache-test-{}-{identifier}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TestDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn checked() -> Outcome {
    Outcome::Checked(CheckedOutcome::new(Vec::new()))
}

fn opened(root: &Path, fingerprint: &str) -> OutcomeCache {
    OutcomeCache::with_fingerprint(root, root.join("cache"), fingerprint)
}

#[test]
fn bincode_round_trip_reuses_deterministic_outcomes_only() {
    let directory = TestDirectory::new();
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
    assert!(
        !root.join("cache").read_dir().unwrap().any(|entry| entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .ends_with(".tmp"))
    );
}

#[test]
fn stat_signature_invalidates_even_when_content_is_unchanged() {
    let directory = TestDirectory::new();
    let root = directory.path();
    let path = root.join("app.py");
    fs::write(&path, "VALUE = 1\n").unwrap();
    let mut cache = opened(root, "toolchain-a");
    assert!(cache.insert("app.py", checked()));
    assert!(cache.save());
    assert_eq!(opened(root, "toolchain-a").lookup("app.py"), Some(checked()));

    fs::write(&path, "VALUE = 1\n").unwrap();
    assert_eq!(opened(root, "toolchain-a").lookup("app.py"), None);
    fs::write(&path, "VALUE = 2\n").unwrap();
    assert_eq!(opened(root, "toolchain-a").lookup("app.py"), None);
}

#[test]
fn content_hash_and_toolchain_fingerprint_are_independent_guards() {
    let directory = TestDirectory::new();
    let root = directory.path();
    fs::write(root.join("app.py"), "VALUE = 1\n").unwrap();
    let mut cache = opened(root, "toolchain-a");
    assert!(cache.insert("app.py", checked()));
    cache.entries.get_mut("app.py").unwrap().key.content_hash[0] ^= 0xff;
    cache.dirty = true;
    assert!(cache.save());
    assert_eq!(opened(root, "toolchain-a").lookup("app.py"), None);

    let mut cache = opened(root, "toolchain-a");
    assert!(cache.insert("app.py", checked()));
    assert!(cache.save());
    let other = opened(root, "toolchain-b");
    assert!(other.is_empty());
    assert_eq!(other.lookup("app.py"), None);
}

#[test]
fn corrupt_and_truncated_stores_are_misses_and_can_be_replaced() {
    let directory = TestDirectory::new();
    let root = directory.path();
    fs::write(root.join("app.py"), "VALUE = 1\n").unwrap();
    let mut cache = opened(root, "toolchain-a");
    assert!(cache.insert("app.py", checked()));
    assert!(cache.save());
    let store = root.join("cache").join(STORE_NAME);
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
    let directory = TestDirectory::new();
    let root = directory.path();
    fs::write(root.join("app.py"), "VALUE = 1\n").unwrap();
    let blocked = root.join("blocked");
    fs::write(&blocked, "not a directory").unwrap();
    let mut cache = OutcomeCache::with_fingerprint(root, &blocked, "toolchain-a");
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
fn five_hundred_file_save_and_load_meet_the_binary_cache_budget() {
    let directory = TestDirectory::new();
    let root = directory.path();
    let mut cache = opened(root, "toolchain-a");
    for index in 0..500 {
        let name = format!("file-{index}.py");
        fs::write(root.join(&name), format!("VALUE = {index}\n")).unwrap();
        assert!(cache.insert(&name, checked()));
    }
    let started = Instant::now();
    assert!(cache.save());
    let save_elapsed = started.elapsed();
    let started = Instant::now();
    let reopened = opened(root, "toolchain-a");
    let load_elapsed = started.elapsed();
    assert_eq!(reopened.len(), 500);
    assert!(
        save_elapsed < Duration::from_millis(5),
        "500-file save took {save_elapsed:?}"
    );
    assert!(
        load_elapsed < Duration::from_millis(5),
        "500-file load took {load_elapsed:?}"
    );
}
