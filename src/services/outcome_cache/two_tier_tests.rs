use std::fs;
use std::path::{Path, PathBuf};

use crate::reports::findings::{Finding, Severity};
use crate::reports::outcomes::{CheckedOutcome, Outcome, RustBackendFacts};
use crate::services::outcome_cache::OutcomeCache;
use crate::services::test_support::TestDirectory;

fn opened(root: &Path, fingerprint: &str) -> OutcomeCache {
    OutcomeCache::with_cwd_and_fingerprint(root, root, root.join("cache"), fingerprint)
}

fn checked_with_facts() -> Outcome {
    let mut checked = CheckedOutcome::new(vec![Finding::code("app.py", 1, "STR-1", Severity::Error, "too long")]);
    checked.clone_blocks.push((7, "def settle():".to_string()));
    checked.script_specs.push(("fastapi".to_string(), 3));
    checked.source_signature = Some((1, 2, 3, 4, 5));
    Outcome::checked(checked)
}

fn light_only(outcome: &Outcome) -> Outcome {
    match outcome {
        Outcome::Checked(checked) => Outcome::checked(CheckedOutcome::new(checked.findings.clone())),
        other => other.clone(),
    }
}

fn seed(root: &Path) -> (Outcome, PathBuf) {
    fs::write(root.join("app.py"), "VALUE = 1\n").unwrap();
    let outcome = checked_with_facts();
    let mut cache = opened(root, "toolchain-a");
    assert!(cache.insert("app.py", outcome.clone()));
    assert!(cache.save());
    let store_path = cache.store_path().to_path_buf();
    assert!(store_path.is_file());
    let stored: Vec<String> = fs::read_dir(root.join("cache"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert!(!stored.iter().any(|name| name.contains("facts")));
    (outcome, store_path)
}

#[test]
fn light_and_full_batches_restore_from_the_single_atomic_store() {
    let directory = TestDirectory::new("pristine-outcome-cache-atomic");
    let root = directory.path();
    let (outcome, _) = seed(root);
    let reopened = opened(root, "toolchain-a");
    let (light_hits, light_misses) = reopened.lookup_fast_light_batch(&["app.py".to_string()]);
    assert!(light_misses.is_empty());
    assert_eq!(light_hits.get("app.py"), Some(&light_only(&outcome)));

    let (full_hits, full_misses) = reopened.lookup_fast_batch(&["app.py".to_string()]);
    assert!(full_misses.is_empty());
    assert_eq!(full_hits.get("app.py"), Some(&outcome));
    assert_eq!(reopened.lookup("app.py"), Some(outcome));
}

#[test]
fn backend_facts_round_trip_through_the_persistent_store() {
    let directory = TestDirectory::new("pristine-backend-cache");
    let root = directory.path();
    fs::write(root.join("app.rs"), "fn main() { app.nest(prefix, router); }").unwrap();
    let mut checked = CheckedOutcome::new(Vec::new());
    checked.rust_backend = Some(RustBackendFacts {
        has_unresolved_mount: true,
        ..RustBackendFacts::default()
    });
    let outcome = Outcome::checked(checked);
    let mut cache = opened(root, "toolchain-a");
    assert!(cache.insert("app.rs", outcome.clone()));
    assert!(cache.save());
    assert_eq!(opened(root, "toolchain-a").lookup_fast("app.rs"), Some(outcome));
}

#[test]
fn corrupt_store_invalidates_all_entries_instead_of_dropping_facts() {
    let directory = TestDirectory::new("pristine-outcome-cache-atomic");
    let root = directory.path();
    let (_, store_path) = seed(root);
    fs::write(&store_path, b"not bincode").unwrap();
    let reopened = opened(root, "toolchain-a");
    assert!(reopened.is_empty());
    let (light_hits, light_misses) = reopened.lookup_fast_light_batch(&["app.py".to_string()]);
    assert!(light_hits.is_empty());
    assert_eq!(light_misses, vec!["app.py".to_string()]);
    let (full_hits, full_misses) = reopened.lookup_fast_batch(&["app.py".to_string()]);
    assert!(full_hits.is_empty());
    assert_eq!(full_misses, vec!["app.py".to_string()]);
    assert_eq!(reopened.lookup("app.py"), None);
}

#[test]
fn missing_facts_for_checked_entry_is_a_cache_miss() {
    let directory = TestDirectory::new("pristine-outcome-cache-atomic");
    let root = directory.path();
    seed(root);
    let mut reopened = opened(root, "toolchain-a");
    reopened.facts.remove("app.py");
    assert_eq!(reopened.lookup("app.py"), None);
    assert_eq!(reopened.lookup_fast("app.py"), None);
    let (hits, misses) = reopened.lookup_fast_light_batch(&["app.py".to_string()]);
    assert!(hits.is_empty());
    assert_eq!(misses, vec!["app.py".to_string()]);
    let (hits, misses) = reopened.lookup_fast_batch(&["app.py".to_string()]);
    assert!(hits.is_empty());
    assert_eq!(misses, vec!["app.py".to_string()]);

    reopened.dirty = true;
    assert!(reopened.save());
    assert!(opened(root, "toolchain-a").is_empty());
}

#[test]
fn replacing_a_checked_file_drops_stale_facts() {
    let directory = TestDirectory::new("pristine-outcome-cache-atomic");
    let root = directory.path();
    seed(root);
    let mut reopened = opened(root, "toolchain-a");
    assert!(reopened.insert("app.py", Outcome::Unsupported("no grammar".to_string())));
    assert!(reopened.save());

    let third = opened(root, "toolchain-a");
    assert!(!third.facts.contains_key("app.py"));
    assert_eq!(
        third.lookup("app.py"),
        Some(Outcome::Unsupported("no grammar".to_string()))
    );
}

#[test]
fn every_finding_shape_survives_a_compact_round_trip() {
    let directory = TestDirectory::new("pristine-outcome-cache-compact");
    let root = directory.path();
    fs::write(root.join("app.py"), "VALUE = 1\n").unwrap();
    fs::write(root.join("script.ts"), "export const value = 1;\n").unwrap();
    fs::write(root.join("data.bin"), "binary\n").unwrap();
    let findings = vec![
        Finding::code("app.py", 1, "STR-1", Severity::Error, "file has 210 lines"),
        Finding::code("app.py", 2, "STR-1", Severity::Warning, "file has 205 lines"),
        Finding::verification("app.py", 3, "DEP-3", Severity::Warning, "import cycle"),
        Finding::verification("app.py", 4, "DEP-3", Severity::Error, "import cycle"),
        Finding::code("elsewhere.py", 5, "STR-4", Severity::Warning, "comment below code"),
    ];
    let checked = Outcome::checked(CheckedOutcome::new(findings));
    let mut cache = opened(root, "toolchain-a");
    assert!(cache.insert("app.py", checked.clone()));
    assert!(cache.insert("script.ts", Outcome::Skipped("prose".to_string())));
    assert!(cache.insert("data.bin", Outcome::Unsupported("no grammar".to_string())));
    assert!(cache.save());

    let reopened = opened(root, "toolchain-a");
    assert_eq!(reopened.lookup("app.py"), Some(checked));
    assert_eq!(
        reopened.lookup("script.ts"),
        Some(Outcome::Skipped("prose".to_string()))
    );
    assert_eq!(
        reopened.lookup("data.bin"),
        Some(Outcome::Unsupported("no grammar".to_string()))
    );
}

#[test]
fn repeated_findings_stay_compact_on_disk() {
    let directory = TestDirectory::new("pristine-outcome-cache-compact");
    let root = directory.path();
    fs::write(root.join("app.py"), "VALUE = 1\n").unwrap();
    let message = "file has 210 lines, over the 200 line hard limit; split along cohesive responsibilities";
    let findings: Vec<Finding> = (0..200)
        .map(|line| Finding::code("app.py", line, "STR-1", Severity::Error, message))
        .collect();
    let checked = Outcome::checked(CheckedOutcome::new(findings));
    let mut cache = opened(root, "toolchain-a");
    assert!(cache.insert("app.py", checked.clone()));
    assert!(cache.save());

    let size = fs::metadata(cache.store_path()).unwrap().len();
    assert!(size < 8_192, "200 repeated findings took {size} bytes");
    assert_eq!(opened(root, "toolchain-a").lookup("app.py"), Some(checked));
}
