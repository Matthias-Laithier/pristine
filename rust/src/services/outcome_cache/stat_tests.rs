use std::fs;
use std::path::Path;

use rustc_hash::FxHashMap;

use super::OutcomeCache;
use super::entries::StatSignature;
use super::stats::file_stat_signature;
use super::store::RACY_WINDOW_NS;
use crate::files::paths::FileStat;
use crate::reports::findings::{Finding, Severity};
use crate::reports::outcomes::{CheckedOutcome, Outcome};
use crate::services::test_support::TestDirectory;

#[test]
fn discovered_stats_match_metadata_and_cover_path_forms() {
    let directory = TestDirectory::new("pristine-outcome-stat-forms");
    let root = directory.path();
    let path = root.join("file.py");
    fs::write(&path, "value = 1\n").unwrap();
    let metadata = fs::metadata(&path).unwrap();
    let stat = FileStat::from_metadata(&metadata);
    let signature = StatSignature::from_file_stat(&stat);
    assert_eq!(signature, StatSignature::from_metadata(&metadata));
    assert_eq!(file_stat_signature(&path, root, None), Some(signature));

    let relative = path.strip_prefix(root).unwrap();
    let mut cached = stat;
    cached.size += 1;
    let cached_signature = StatSignature::from_file_stat(&cached);
    let mut stats = FxHashMap::default();
    stats.insert(path.to_string_lossy().into_owned(), cached);
    assert_eq!(
        file_stat_signature(relative, root, Some(&stats)),
        Some(cached_signature)
    );

    stats.clear();
    stats.insert(relative.to_string_lossy().into_owned(), cached);
    assert_eq!(
        file_stat_signature(relative, root, Some(&stats)),
        Some(cached_signature)
    );
}

#[cfg(unix)]
#[test]
fn discovered_stats_cover_resolved_paths() {
    let directory = TestDirectory::new("pristine-outcome-stat-resolved");
    let root = directory.path();
    let target = root.join("target.py");
    let link = root.join("link.py");
    fs::write(&target, "value = 1\n").unwrap();
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let stat = FileStat::from_metadata(&fs::metadata(&target).unwrap());
    let mut cached = stat;
    cached.size += 1;
    let mut stats = FxHashMap::default();
    let canonical = fs::canonicalize(&target).unwrap();
    stats.insert(canonical.to_string_lossy().into_owned(), cached);
    assert_eq!(
        file_stat_signature(&link, root, Some(&stats)),
        Some(StatSignature::from_file_stat(&cached))
    );
}

fn opened(root: &Path) -> OutcomeCache {
    OutcomeCache::with_cwd_and_fingerprint(root, root, root.join("cache"), "toolchain-a")
}

fn outcome_with_fact(path: &str, module: &str) -> Outcome {
    let mut checked = CheckedOutcome::new(vec![Finding::code(path, 1, "STR-1", Severity::Warning, "long")]);
    checked.script_specs.push((module.to_string(), 1));
    Outcome::checked(checked)
}

#[test]
fn insert_digests_batch_memoizes_contracts_and_skips_invalid_or_unchecked() {
    let directory = TestDirectory::new("pristine-outcome-batch-insert");
    let root = directory.path();
    fs::create_dir_all(root.join("pkg_a/sub")).unwrap();
    fs::create_dir_all(root.join("pkg_b")).unwrap();
    fs::write(root.join("pkg_a/pristine.toml"), "exclude = [\"gen/**\"]\n").unwrap();
    fs::write(root.join("pkg_a/sub/a.py"), "VALUE = 1\n").unwrap();
    fs::write(root.join("pkg_b/b.py"), "VALUE = 2\n").unwrap();
    fs::write(root.join("pkg_b/bad.py"), "VALUE = 3\n").unwrap();

    let a_outcome = outcome_with_fact("pkg_a/sub/a.py", "mod_a");
    let b_outcome = outcome_with_fact("pkg_b/b.py", "mod_b");
    let unchecked = Outcome::Unchecked("syntax".to_string());
    let mut cache = opened(root);
    let items = [
        ("pkg_a/sub/a.py", blake3::hash(b"VALUE = 1\n").into(), &a_outcome),
        ("pkg_b/b.py", blake3::hash(b"VALUE = 2\n").into(), &b_outcome),
        ("pkg_b/bad.py", blake3::hash(b"VALUE = 3\n").into(), &unchecked),
        ("../outside.py", blake3::hash(b"x").into(), &a_outcome),
    ];
    cache.insert_digests_batch(&items, OutcomeCache::now_ns());
    assert_eq!(cache.len(), 2);
    assert!(cache.save());

    let reopened = opened(root);
    let paths = vec!["pkg_a/sub/a.py".to_string(), "pkg_b/b.py".to_string()];
    let (hits, misses) = reopened.lookup_fast_batch(&paths);
    assert!(misses.is_empty());
    assert_eq!(hits.get("pkg_a/sub/a.py"), Some(&a_outcome));
    assert_eq!(hits.get("pkg_b/b.py"), Some(&b_outcome));
}

#[cfg(unix)]
#[test]
fn racy_clean_guard_skips_content_hash_only_for_old_entries_and_invalidates_on_edit() {
    let directory = TestDirectory::new("pristine-outcome-racy-guard");
    let root = directory.path();
    let app = root.join("app.py");
    fs::write(&app, "VALUE = 1\n").unwrap();
    let expected = outcome_with_fact("app.py", "mod_a");
    let mut cache = opened(root);
    assert!(cache.insert("app.py", expected.clone()));
    assert!(cache.save());

    let mut reopened = opened(root);
    reopened.entries.get_mut("app.py").unwrap().key.content_hash[0] ^= 0xff;
    assert_eq!(reopened.lookup_fast("app.py"), None);
    reopened.entries.get_mut("app.py").unwrap().recorded_ns = 0;
    assert_eq!(reopened.lookup_fast("app.py"), None);

    let mut stat = FileStat::from_metadata(&fs::metadata(&app).unwrap());
    let backdated = stat.mtime_ns.min(stat.ctime_ns) - i128::from(RACY_WINDOW_NS) - 10;
    stat.mtime_ns = backdated;
    stat.ctime_ns = backdated;
    let entry = reopened.entries.get_mut("app.py").unwrap();
    entry.key.signature.mtime_ns = backdated;
    entry.key.signature.ctime_ns = backdated;
    entry.recorded_ns = OutcomeCache::now_ns();
    {
        let _stats = crate::files::paths::fresh_file_stats();
        crate::files::paths::record_discovered_file_stat("app.py", stat);
        assert_eq!(reopened.lookup_fast("app.py"), Some(expected));
    }
    assert_eq!(reopened.lookup_fast("app.py"), None);
}

#[test]
fn take_fast_batch_consumes_full_hits_and_preserves_partial_hits_when_saving() {
    let directory = TestDirectory::new("pristine-outcome-take-batch");
    let root = directory.path();
    fs::write(root.join("a.py"), "VALUE = 1\n").unwrap();
    fs::write(root.join("b.py"), "VALUE = 2\n").unwrap();
    let a = outcome_with_fact("a.py", "mod_a");
    let b = outcome_with_fact("b.py", "mod_b");
    let mut cache = opened(root);
    assert!(cache.insert("a.py", a.clone()));
    assert!(cache.insert("b.py", b.clone()));
    assert!(cache.save());

    let paths = vec!["a.py".to_string(), "b.py".to_string()];
    let mut full = opened(root);
    let (hits, misses) = full.take_fast_batch(&paths, true, true);
    assert!(misses.is_empty());
    assert_eq!(hits.get("a.py"), Some(&a));
    assert_eq!(hits.get("b.py"), Some(&b));
    assert!(full.is_empty());

    fs::write(root.join("b.py"), "VALUE = 22\n").unwrap();
    let mut partial = opened(root);
    let (hits, misses) = partial.take_fast_batch(&paths, true, true);
    assert_eq!(hits.get("a.py"), Some(&a));
    assert_eq!(misses, vec!["b.py".to_string()]);
    assert!(partial.entries.contains_key("a.py") && partial.facts.contains_key("a.py"));

    let mut filtered = opened(root);
    let (hits, misses) = filtered.take_fast_batch(&paths, false, false);
    assert_eq!(misses, vec!["b.py".to_string()]);
    assert!(hits.contains_key("a.py") && !filtered.entries.contains_key("a.py"));
}
