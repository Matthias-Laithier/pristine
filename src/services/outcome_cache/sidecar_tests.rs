use std::fs;
use std::path::Path;

use crate::reports::findings::{Finding, Severity};
use crate::reports::outcomes::{CheckedOutcome, Outcome};
use crate::services::outcome_cache::OutcomeCache;
use crate::services::outcome_cache::store::{delta_store_path, facts_store_path};
use crate::services::test_support::TestDirectory;

fn opened(root: &Path, fingerprint: &str) -> OutcomeCache {
    OutcomeCache::with_cwd_and_fingerprint(root, root, root.join("cache"), fingerprint)
}

fn checked_with_facts() -> Outcome {
    let mut checked = CheckedOutcome::new(vec![Finding::code("app.py", 1, "STR-1", Severity::Error, "too long")]);
    checked.clone_blocks.push((7, "def settle():".to_string()));
    checked.script_specs.push(("fastapi".to_string(), 3));
    Outcome::checked(checked)
}

fn seed(root: &Path) -> (Outcome, std::path::PathBuf) {
    fs::write(root.join("app.py"), "VALUE = 1\n").unwrap();
    let outcome = checked_with_facts();
    let mut cache = opened(root, "toolchain-a");
    assert!(cache.insert("app.py", outcome.clone()));
    assert!(cache.save());
    let store_path = cache.store_path().to_path_buf();
    (outcome, store_path)
}

#[test]
fn open_and_light_lookup_do_not_load_facts_sidecar() {
    let directory = TestDirectory::new("pristine-sidecar-lazy");
    let root = directory.path();
    let (outcome, _) = seed(root);
    let reopened = opened(root, "toolchain-a");
    assert!(!reopened.facts_loaded);
    assert!(reopened.base_facts.get().is_none());

    let (hits, misses) = reopened.lookup_fast_light_batch(&["app.py".to_string()]);
    assert!(misses.is_empty());
    assert!(hits.contains_key("app.py"));
    assert!(reopened.base_facts.get().is_none());

    let (full_hits, full_misses) = reopened.lookup_fast_batch(&["app.py".to_string()]);
    assert!(full_misses.is_empty());
    assert_eq!(full_hits.get("app.py"), Some(&outcome));
    assert!(reopened.base_facts.get().is_some());
}

#[test]
fn missing_or_corrupt_facts_sidecar_turns_checked_entries_into_misses() {
    let directory = TestDirectory::new("pristine-sidecar-corrupt");
    let root = directory.path();
    let (_, store_path) = seed(root);
    let sidecar = facts_store_path(&store_path);
    assert!(sidecar.is_file());

    fs::remove_file(&sidecar).unwrap();
    let mut missing = opened(root, "toolchain-a");
    assert_eq!(missing.lookup("app.py"), None);
    let (hits, misses) = missing.take_fast_batch(&["app.py".to_string()], true, false);
    assert!(hits.is_empty());
    assert_eq!(misses, vec!["app.py".to_string()]);

    fs::write(&sidecar, b"not valid facts bincode").unwrap();
    let mut corrupt = opened(root, "toolchain-a");
    assert_eq!(corrupt.lookup_fast("app.py"), None);
    let (hits, misses) = corrupt.take_fast_batch(&["app.py".to_string()], true, false);
    assert!(hits.is_empty());
    assert_eq!(misses, vec!["app.py".to_string()]);
}

#[test]
fn mismatched_sidecar_generation_turns_checked_entries_into_misses() {
    let directory = TestDirectory::new("pristine-sidecar-gen");
    let other_dir = TestDirectory::new("pristine-sidecar-gen-other");
    let (_, store_path) = seed(directory.path());
    let (_, other_store) = seed(other_dir.path());
    fs::copy(facts_store_path(&other_store), facts_store_path(&store_path)).unwrap();

    let mut reopened = opened(directory.path(), "toolchain-a");
    assert_eq!(reopened.lookup("app.py"), None);
    let (hits, misses) = reopened.take_fast_batch(&["app.py".to_string()], true, false);
    assert!(hits.is_empty());
    assert_eq!(misses, vec!["app.py".to_string()]);
}

fn outcome_with_tag(path: &str, rule: &str, line: usize) -> Outcome {
    let mut checked = CheckedOutcome::new(vec![Finding::code(path, line, rule, Severity::Error, "tag")]);
    checked.clone_blocks.push((line, format!("def f_{rule}():")));
    checked.script_specs.push((rule.to_string(), line));
    Outcome::checked(checked)
}

fn seed_g1_for_delta(root: &Path) -> (Outcome, std::path::PathBuf) {
    let a_v1 = outcome_with_tag("a.py", "R-A1", 1);
    let mut initial = opened(root, "toolchain-a");
    for (index, name) in ["a.py", "b.py", "d.py", "e.py", "f.py", "g.py", "h.py", "i.py"]
        .into_iter()
        .enumerate()
    {
        fs::write(root.join(name), format!("VALUE_{index} = {index}\n")).unwrap();
        let outcome = if index == 0 {
            a_v1.clone()
        } else {
            outcome_with_tag(name, &format!("R-{index}-BASE-UNIQUE-TAG"), index + 1)
        };
        assert!(initial.insert(name, outcome));
    }
    assert!(initial.save());
    let delta_path = delta_store_path(initial.store_path());
    assert!(!delta_path.exists());
    (a_v1, delta_path)
}

#[test]
fn compact_after_delta_preserves_g1_and_delta_facts_when_facts_not_loaded() {
    let directory = TestDirectory::new("pristine-sidecar-compact-after-delta");
    let root = directory.path();
    let (a_v1, delta_path) = seed_g1_for_delta(root);
    let b_v2 = outcome_with_tag("b.py", "R-B2", 5);
    let c_v1 = outcome_with_tag("c.py", "R-C1", 9);

    fs::write(root.join("b.py"), "VALUE = 2\n").unwrap();
    let mut delta_writer = opened(root, "toolchain-a");
    assert!(!delta_writer.facts_loaded);
    assert!(delta_writer.insert("b.py", b_v2.clone()));
    assert!(delta_writer.save());
    assert!(delta_path.is_file());

    fs::write(root.join("c.py"), "VALUE = 3\n").unwrap();
    fs::write(root.join("d.py"), "VALUE = 4\n").unwrap();
    let mut compactor = opened(root, "toolchain-a");
    assert!(!compactor.facts_loaded);
    assert!(compactor.insert("c.py", c_v1.clone()));
    assert!(compactor.insert("d.py", outcome_with_tag("d.py", "R-D2", 11)));
    assert!(compactor.save());
    assert!(!delta_path.exists());

    let reopened = opened(root, "toolchain-a");
    let keys = ["a.py".to_string(), "b.py".to_string(), "c.py".to_string()];
    let (hits, misses) = reopened.lookup_fast_batch(&keys);
    assert!(misses.is_empty());
    assert_eq!(hits.get("a.py"), Some(&a_v1));
    assert_eq!(hits.get("b.py"), Some(&b_v2));
    assert_eq!(hits.get("c.py"), Some(&c_v1));
}
