use std::fs;
use std::path::Path;

use rustc_hash::FxHashMap;

use crate::reports::findings::{Finding, Severity};
use crate::reports::outcomes::{CheckedOutcome, Outcome};
use crate::services::outcome_cache::{OutcomeCache, STORE_NAME};
use crate::services::test_support::TestDirectory;

use super::store::FACTS_STORE_NAME;

fn opened(root: &Path, fingerprint: &str) -> OutcomeCache {
    OutcomeCache::with_fingerprint(root, root.join("cache"), fingerprint)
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

fn seed(root: &Path) -> Outcome {
    fs::write(root.join("app.py"), "VALUE = 1\n").unwrap();
    let outcome = checked_with_facts();
    let mut cache = opened(root, "toolchain-a");
    assert!(cache.insert("app.py", outcome.clone()));
    assert!(cache.save());
    assert!(root.join("cache").join(FACTS_STORE_NAME).is_file());
    outcome
}

#[test]
fn light_batch_returns_findings_without_heavy_facts() {
    let directory = TestDirectory::new("pristine-outcome-cache-two-tier");
    let root = directory.path();
    let outcome = seed(root);
    let reopened = opened(root, "toolchain-a");
    let (hits, misses) = reopened.lookup_fast_light_batch(&["app.py".to_string()]);
    assert!(misses.is_empty());
    assert_eq!(hits.get("app.py"), Some(&light_only(&outcome)));
    assert_eq!(reopened.lookup("app.py"), Some(outcome));
}

#[test]
fn hydration_restores_cached_heavy_facts() {
    let directory = TestDirectory::new("pristine-outcome-cache-two-tier");
    let root = directory.path();
    let outcome = seed(root);
    let mut reopened = opened(root, "toolchain-a");
    let (mut hits, _) = reopened.lookup_fast_light_batch(&["app.py".to_string()]);
    assert_eq!(hits.get("app.py"), Some(&light_only(&outcome)));
    reopened.hydrate_facts(&mut hits);
    assert_eq!(hits.get("app.py"), Some(&outcome));
}

#[test]
fn corrupt_facts_store_degrades_to_light_hits() {
    let directory = TestDirectory::new("pristine-outcome-cache-two-tier");
    let root = directory.path();
    let outcome = seed(root);
    fs::write(root.join("cache").join(FACTS_STORE_NAME), b"not bincode").unwrap();
    let reopened = opened(root, "toolchain-a");
    let (hits, misses) = reopened.lookup_fast_light_batch(&["app.py".to_string()]);
    assert!(misses.is_empty());
    assert_eq!(hits.get("app.py"), Some(&light_only(&outcome)));
    assert_eq!(reopened.lookup("app.py"), Some(light_only(&outcome)));
}

#[test]
fn replacing_a_checked_file_drops_stale_facts() {
    let directory = TestDirectory::new("pristine-outcome-cache-two-tier");
    let root = directory.path();
    seed(root);
    let mut reopened = opened(root, "toolchain-a");
    assert!(reopened.insert("app.py", Outcome::Unsupported("no grammar".to_string())));
    assert!(reopened.save());

    let mut hydrated: FxHashMap<String, Outcome> = FxHashMap::default();
    hydrated.insert("app.py".to_string(), Outcome::checked(CheckedOutcome::new(Vec::new())));
    let mut third = opened(root, "toolchain-a");
    third.hydrate_facts(&mut hydrated);
    assert_eq!(
        hydrated.get("app.py"),
        Some(&Outcome::checked(CheckedOutcome::new(Vec::new())))
    );
}

#[test]
fn missing_facts_tier_invalidates_light_entries() {
    let directory = TestDirectory::new("pristine-outcome-cache-two-tier");
    let root = directory.path();
    seed(root);
    fs::remove_file(root.join("cache").join(FACTS_STORE_NAME)).unwrap();
    let reopened = opened(root, "toolchain-a");
    assert!(reopened.is_empty());
    assert_eq!(reopened.lookup("app.py"), None);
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

    let size = fs::metadata(root.join("cache").join(STORE_NAME)).unwrap().len();
    assert!(size < 8_192, "200 repeated findings took {size} bytes");
    assert_eq!(opened(root, "toolchain-a").lookup("app.py"), Some(checked));
}
