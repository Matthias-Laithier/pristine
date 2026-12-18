use std::fs;
use std::path::{Path, PathBuf};

use crate::files::paths::{FileStat, fresh_file_stats, record_discovered_file_stat};
use crate::reports::findings::{Finding, Severity};
use crate::reports::outcomes::{CheckedOutcome, Outcome};
use crate::services::outcome_cache::OutcomeCache;
use crate::services::test_support::TestDirectory;

fn with_current_dir<R>(directory: &Path, operation: impl FnOnce() -> R) -> R {
    let guard = crate::TEST_CWD_LOCK.lock().unwrap_or_else(|error| error.into_inner());
    let previous = std::env::current_dir().expect("read current directory");
    std::env::set_current_dir(directory).expect("change current directory");
    let restore = Restore {
        previous,
        _guard: guard,
    };
    let outcome = operation();
    drop(restore);
    outcome
}

struct Restore<'a> {
    previous: PathBuf,
    _guard: std::sync::MutexGuard<'a, ()>,
}

impl Drop for Restore<'_> {
    fn drop(&mut self) {
        let _ = std::env::set_current_dir(&self.previous);
    }
}

fn outcome() -> Outcome {
    Outcome::checked(CheckedOutcome::new(vec![Finding::code(
        "audit/models.py",
        3,
        "STR-1",
        Severity::Warning,
        "file has 204 lines",
    )]))
}

fn seed(root: &Path) {
    fs::create_dir_all(root.join("src/pristine/audit")).unwrap();
    fs::write(root.join("src/pristine/audit/models.py"), "VALUE = 1\n").unwrap();
}

#[test]
fn subdirectory_keys_share_the_repository_store() {
    let directory = TestDirectory::new("pristine-outcome-cache-subdirectory");
    let root = directory.path();
    seed(root);
    let nested = root.join("src/pristine");
    let mut cache = OutcomeCache::with_fingerprint(root, root.join("cache"), "toolchain-a");
    assert!(cache.insert("src/pristine/audit/models.py", outcome()));
    assert!(cache.save());

    let reopened = OutcomeCache::with_fingerprint(root, root.join("cache"), "toolchain-a");
    assert_eq!(reopened.len(), 1);
    assert_eq!(reopened.lookup("src/pristine/audit/models.py"), Some(outcome()));
    let (hits, misses) = reopened.lookup_fast_light_batch(&["src/pristine/audit/models.py".to_string()]);
    assert!(misses.is_empty());
    assert_eq!(hits.get("src/pristine/audit/models.py"), Some(&outcome()));

    with_current_dir(&nested, || {
        let mut cache = OutcomeCache::with_fingerprint(root, root.join("cache"), "toolchain-a");
        assert_eq!(cache.lookup("audit/models.py"), Some(outcome()));
        assert_eq!(cache.lookup("src/pristine/audit/models.py"), Some(outcome()));
        assert!(cache.insert("audit/models.py", outcome()));
        assert!(cache.save());
        assert_eq!(cache.len(), 1);
    });
}

#[test]
fn paths_outside_the_repository_stay_relative_to_it() {
    let directory = TestDirectory::new("pristine-outcome-cache-subdirectory");
    let root = directory.path();
    seed(root);
    let elsewhere = TestDirectory::new("pristine-outcome-cache-elsewhere");
    with_current_dir(elsewhere.path(), || {
        let mut cache = OutcomeCache::with_fingerprint(root, root.join("cache"), "toolchain-a");
        assert!(!cache.insert("audit/models.py", outcome()));
        assert!(cache.insert("src/pristine/audit/models.py", outcome()));
        assert!(cache.save());
        assert_eq!(cache.lookup("src/pristine/audit/models.py"), Some(outcome()));
    });
    assert_eq!(
        OutcomeCache::with_fingerprint(root, root.join("cache"), "toolchain-a").len(),
        1
    );
}

#[test]
fn subdirectory_entries_reuse_discovered_stats_without_extra_lookups() {
    let directory = TestDirectory::new("pristine-outcome-cache-subdirectory");
    let root = directory.path();
    seed(root);
    let nested = root.join("src/pristine");
    let target = fs::canonicalize(nested.join("audit/models.py")).unwrap();
    let mut cached = FileStat::from_metadata(&fs::metadata(&target).unwrap());
    cached.size += 1;
    with_current_dir(&nested, || {
        let _stats = fresh_file_stats();
        record_discovered_file_stat(&target.to_string_lossy(), cached);
        let mut cache = OutcomeCache::with_fingerprint(root, root.join("cache"), "toolchain-a");
        assert!(cache.insert_with_bytes("audit/models.py", b"VALUE = 1\n", outcome()));
        assert!(cache.save());
        let (hits, misses) = cache.lookup_fast_light_batch(&["audit/models.py".to_string()]);
        assert!(misses.is_empty());
        assert_eq!(hits.get("audit/models.py"), Some(&outcome()));
        assert_eq!(cache.lookup_fast("audit/models.py"), Some(outcome()));
    });
}
