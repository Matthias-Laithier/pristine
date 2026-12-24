use std::fs;
use std::path::Path;

use crate::files::paths::{fresh_file_stats, record_discovered_dir_markers};
use crate::reports::findings::{Finding, Severity};
use crate::services::test_support::TestDirectory;

use super::PathCheckCache;
use super::fingerprint::{RACY_WINDOW_NS, compute_fingerprint};
use super::store::collect_ancestor_dirs;

fn sample_finding() -> Finding {
    Finding::code("src/a.rs", 12, "DEP-6", Severity::Warning, "unused dep")
}

fn write_file(root: &Path, rel: &str, content: &str) -> String {
    let full = root.join(rel);
    if let Some(parent) = full.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(&full, content).unwrap();
    rel.to_string()
}

fn safe_time_after_now() -> i64 {
    super::store::current_time_ns() + RACY_WINDOW_NS * 10
}

#[test]
fn round_trip_hit_returns_cached_findings() {
    let tmp = TestDirectory::new("pristine-path-cache");
    let cache_dir = tmp.path().join("cache");
    let file = write_file(tmp.path(), "src/a.rs", "fn main() {}\n");
    let files = vec![file];
    let safe_now = safe_time_after_now();

    let cache = PathCheckCache::with_context(tmp.path(), tmp.path(), cache_dir.clone(), "tc1", &files, &["DEP-6"])
        .expect("cache should open");
    assert!(cache.load_at(safe_now).is_none());
    let expected = vec![sample_finding()];
    assert!(cache.save_at(&expected, safe_now));

    let reopened = PathCheckCache::with_context(tmp.path(), tmp.path(), cache_dir, "tc1", &files, &["DEP-6"])
        .expect("reopened cache");
    assert_eq!(reopened.load_at(safe_now), Some(expected));
}

#[test]
fn file_stat_change_invalidates_cache() {
    let tmp = TestDirectory::new("pristine-path-cache");
    let cache_dir = tmp.path().join("cache");
    let file = write_file(tmp.path(), "src/a.rs", "fn a() {}\n");
    let files = vec![file];
    let safe_now = safe_time_after_now();

    let cache = PathCheckCache::with_context(tmp.path(), tmp.path(), cache_dir.clone(), "tc1", &files, &["DEP-6"])
        .expect("cache should open");
    assert!(cache.save_at(&[sample_finding()], safe_now));

    write_file(tmp.path(), "src/a.rs", "fn a_changed() {}\n");
    let reopened = PathCheckCache::with_context(tmp.path(), tmp.path(), cache_dir, "tc1", &files, &["DEP-6"])
        .expect("reopened cache");
    assert!(reopened.load_at(safe_now).is_none());
}

#[test]
fn file_add_and_remove_invalidate_cache() {
    let tmp = TestDirectory::new("pristine-path-cache");
    let cache_dir = tmp.path().join("cache");
    let file_a = write_file(tmp.path(), "src/a.rs", "fn a() {}\n");
    let file_b = write_file(tmp.path(), "src/b.rs", "fn b() {}\n");
    let safe_now = safe_time_after_now();

    let single = vec![file_a.clone()];
    let both = vec![file_a, file_b];
    let cache = PathCheckCache::with_context(tmp.path(), tmp.path(), cache_dir.clone(), "tc1", &single, &["DEP-6"])
        .expect("cache should open");
    assert!(cache.save_at(&[sample_finding()], safe_now));

    let with_extra = PathCheckCache::with_context(tmp.path(), tmp.path(), cache_dir, "tc1", &both, &["DEP-6"])
        .expect("cache with extra file");
    assert!(with_extra.load_at(safe_now).is_none());
}

#[test]
fn ancestor_manifest_edit_invalidates_cache() {
    let tmp = TestDirectory::new("pristine-path-cache");
    let cache_dir = tmp.path().join("cache");
    fs::create_dir(tmp.path().join(".git")).unwrap();
    write_file(tmp.path(), "pristine.toml", "[limits]\nfile_lines = 200\n");
    let file = write_file(tmp.path(), "src/nested/a.rs", "fn a() {}\n");
    let files = vec![file];
    let safe_now = safe_time_after_now();

    let cache = PathCheckCache::with_context(tmp.path(), tmp.path(), cache_dir.clone(), "tc1", &files, &["DEP-6"])
        .expect("cache should open");
    assert!(cache.save_at(&[sample_finding()], safe_now));
    assert!(cache.load_at(safe_now).is_some());

    write_file(tmp.path(), "pristine.toml", "[limits]\nfile_lines = 150\n");
    let reopened = PathCheckCache::with_context(tmp.path(), tmp.path(), cache_dir.clone(), "tc1", &files, &["DEP-6"])
        .expect("reopened cache");
    assert!(reopened.load_at(safe_now).is_none());

    for extra in [".env", "tsconfig.base.json"] {
        let current =
            PathCheckCache::with_context(tmp.path(), tmp.path(), cache_dir.clone(), "tc1", &files, &["DEP-6"])
                .expect("cache before edit");
        assert!(current.save_at(&[sample_finding()], safe_now));
        write_file(tmp.path(), extra, "CHANGED=1\n");
        let after = PathCheckCache::with_context(tmp.path(), tmp.path(), cache_dir.clone(), "tc1", &files, &["DEP-6"])
            .expect("cache after edit");
        assert!(after.load_at(safe_now).is_none(), "{extra} must invalidate cache");
    }
}

#[test]
fn racy_mtime_prevents_stale_hit() {
    let tmp = TestDirectory::new("pristine-path-cache");
    let cache_dir = tmp.path().join("cache");
    let file = write_file(tmp.path(), "src/a.rs", "fn a() {}\n");
    let files = vec![file];
    let now = super::store::current_time_ns();

    let cache = PathCheckCache::with_context(tmp.path(), tmp.path(), cache_dir.clone(), "tc1", &files, &["DEP-6"])
        .expect("cache should open");
    assert!(cache.save_at(&[sample_finding()], now));
    assert!(cache.load_at(now).is_none(), "racy save timestamp must miss");

    let later = now + RACY_WINDOW_NS * 10;
    assert!(cache.load_at(later).is_none(), "saved_at_ns itself was racy");
}

#[test]
fn cwd_and_check_id_changes_invalidate_cache() {
    let tmp = TestDirectory::new("pristine-path-cache");
    let cache_dir = tmp.path().join("cache");
    let sub = tmp.path().join("sub");
    fs::create_dir(&sub).unwrap();
    let file = write_file(tmp.path(), "src/a.rs", "fn a() {}\n");
    let abs = tmp.path().join(&file).to_string_lossy().to_string();
    let files = vec![abs];
    let safe_now = safe_time_after_now();

    let cache = PathCheckCache::with_context(tmp.path(), tmp.path(), cache_dir.clone(), "tc1", &files, &["DEP-6"])
        .expect("cache should open");
    assert!(cache.save_at(&[sample_finding()], safe_now));

    let other_cwd = PathCheckCache::with_context(tmp.path(), &sub, cache_dir.clone(), "tc1", &files, &["DEP-6"])
        .expect("other cwd cache");
    assert!(other_cwd.load_at(safe_now).is_none());

    let other_check = PathCheckCache::with_context(tmp.path(), tmp.path(), cache_dir, "tc1", &files, &["STR-9"])
        .expect("other check");
    assert!(other_check.load_at(safe_now).is_none());
}

#[test]
fn corrupt_cache_file_falls_back_to_miss() {
    let tmp = TestDirectory::new("pristine-path-cache");
    let cache_dir = tmp.path().join("cache");
    let file = write_file(tmp.path(), "src/a.rs", "fn a() {}\n");
    let files = vec![file];
    let safe_now = safe_time_after_now();

    let cache = PathCheckCache::with_context(tmp.path(), tmp.path(), cache_dir, "tc1", &files, &["DEP-6"])
        .expect("cache should open");
    fs::create_dir_all(cache.store_path().parent().unwrap()).unwrap();
    fs::write(cache.store_path(), b"not-valid-bincode").unwrap();
    assert!(cache.load_at(safe_now).is_none());
}

#[test]
fn ancestor_dirs_normalize_cur_and_parent_components() {
    let tmp = TestDirectory::new("pristine-path-cache-norm");
    let (repo, other) = (tmp.path().join("repo"), tmp.path().join("other"));
    fs::create_dir_all(repo.join(".git")).unwrap();
    fs::create_dir_all(other.join(".git")).unwrap();
    let files = vec!["./foo.rs".to_string(), "../other/bar.rs".to_string()];
    let dirs = collect_ancestor_dirs(&repo, &repo, &files, None);
    assert_eq!(dirs.len(), 2);
    assert!(dirs.contains(&repo) && dirs.contains(&other));
    assert!(dirs.iter().all(|d| !d.to_string_lossy().contains("/.")));
}

#[test]
fn dir_markers_produce_identical_fingerprint() {
    let tmp = TestDirectory::new("pristine-path-cache-markers");
    let root = fs::canonicalize(tmp.path()).unwrap();
    fs::create_dir_all(root.join(".git")).unwrap();
    let file = write_file(&root, "src/a.rs", "fn a() {}\n");
    let files = vec![file];
    let baseline = compute_fingerprint("tc1", &root, &root, &files, &["DEP-6"]).unwrap();
    let _guard = fresh_file_stats();
    record_discovered_dir_markers([(root.clone(), 1 << 16), (root.join("src"), 0)]);
    let marked = compute_fingerprint("tc1", &root, &root, &files, &["DEP-6"]).unwrap();
    assert_eq!(baseline, marked);
}
