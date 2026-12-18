use std::fs;
use std::path::{Path, PathBuf};

use crate::files::paths::{FileStat, fresh_file_stats, record_discovered_file_stat};
use crate::reports::findings::{Finding, Severity};
use crate::reports::outcomes::{CheckedOutcome, Outcome};
use crate::services::outcome_cache::{OutcomeCache, target_root_for_paths_with_override};
use crate::services::test_support::TestDirectory;

pub(super) fn with_current_dir<R>(directory: &Path, operation: impl FnOnce() -> R) -> R {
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

pub(super) fn outcome_for(path: &str, message: &str) -> Outcome {
    Outcome::checked(CheckedOutcome::new(vec![Finding::code(
        path,
        2,
        "STR-4",
        Severity::Warning,
        message,
    )]))
}

pub(super) fn seed(root: &Path) {
    fs::create_dir_all(root.join("src/pristine/audit")).unwrap();
    fs::write(root.join("src/pristine/audit/models.py"), "VALUE = 1\nOTHER = 2\n").unwrap();
}

#[test]
fn stores_are_partitioned_by_canonical_cwd_and_target_root() {
    let directory = TestDirectory::new("pristine-outcome-cache-partition");
    let root = directory.path();
    let other_root = root.join("other_repo");
    fs::create_dir_all(&other_root).unwrap();
    seed(root);
    let nested = root.join("src/pristine");
    let shared_cache = root.join("shared_cache");

    let root_store = with_current_dir(root, || {
        OutcomeCache::with_fingerprint(root, &shared_cache, "toolchain-a")
            .store_path()
            .to_path_buf()
    });
    let nested_store = with_current_dir(&nested, || {
        OutcomeCache::with_fingerprint(root, &shared_cache, "toolchain-a")
            .store_path()
            .to_path_buf()
    });
    let other_target_store = with_current_dir(root, || {
        OutcomeCache::with_fingerprint(&other_root, &shared_cache, "toolchain-a")
            .store_path()
            .to_path_buf()
    });

    assert_ne!(root_store, nested_store);
    assert_ne!(root_store, other_target_store);
    assert_ne!(nested_store, other_target_store);
}

#[test]
fn target_root_handles_external_missing_unrelated_and_override_paths() {
    let directory = TestDirectory::new("pristine-outcome-cache-target-root");
    let workspace = directory.path();
    let repo_a = workspace.join("repo_a");
    let repo_b = workspace.join("repo_b");
    fs::create_dir_all(repo_a.join("pkg")).unwrap();
    fs::create_dir_all(&repo_b).unwrap();
    fs::write(repo_a.join("pkg/mod.py"), "VALUE = 1\n").unwrap();
    fs::write(repo_b.join("other.py"), "VALUE = 2\n").unwrap();
    let caller = workspace.join("caller");
    fs::create_dir_all(&caller).unwrap();

    with_current_dir(&caller, || {
        let missing = workspace.join("does_not_exist.py");
        let single = target_root_for_paths_with_override(&[repo_a.join("pkg/mod.py"), missing.clone()], None);
        assert_eq!(single, Some(fs::canonicalize(repo_a.join("pkg")).unwrap()));
        assert_eq!(target_root_for_paths_with_override(&[missing], None), None);
        assert_eq!(
            target_root_for_paths_with_override(&[repo_a.join("pkg/mod.py"), repo_b.join("other.py")], None),
            None
        );
        let with_override = target_root_for_paths_with_override(
            &[repo_a.join("pkg/mod.py"), repo_b.join("other.py")],
            Some(std::ffi::OsString::from("/tmp/override")),
        );
        assert_eq!(with_override, Some(fs::canonicalize(workspace).unwrap()));
    });
}

#[cfg(unix)]
#[test]
fn target_root_resolves_symlink_ancestors() {
    let directory = TestDirectory::new("pristine-outcome-cache-symlink-root");
    let workspace = directory.path();
    let real = workspace.join("real");
    let link = workspace.join("link");
    fs::create_dir_all(real.join("sub")).unwrap();
    fs::write(real.join("sub/mod.py"), "VALUE = 1\n").unwrap();
    std::os::unix::fs::symlink(&real, &link).unwrap();

    with_current_dir(workspace, || {
        let resolved = target_root_for_paths_with_override(&[link.join("sub/mod.py")], None);
        assert_eq!(resolved, Some(fs::canonicalize(real.join("sub")).unwrap()));
    });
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
    let sub_outcome = outcome_for("audit/models.py", "file has 204 lines");
    with_current_dir(&nested, || {
        let _stats = fresh_file_stats();
        record_discovered_file_stat(&target.to_string_lossy(), cached);
        let mut cache = OutcomeCache::with_fingerprint(root, root.join("cache"), "toolchain-a");
        assert!(cache.insert_with_bytes("audit/models.py", b"VALUE = 1\nOTHER = 2\n", sub_outcome.clone()));
        assert!(cache.save());
        let (hits, misses) = cache.lookup_fast_light_batch(&["audit/models.py".to_string()]);
        assert!(misses.is_empty());
        assert_eq!(hits.get("audit/models.py"), Some(&sub_outcome));
        assert_eq!(cache.lookup_fast("audit/models.py"), Some(sub_outcome));
    });
}
