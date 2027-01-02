use crate::services::test_support::TestDirectory;
use std::fs;
use std::path::Path;

use crate::reports::findings::{Finding, Severity};
use crate::reports::outcomes::{CheckedOutcome, Outcome};
use crate::services::outcome_cache::OutcomeCache;

use super::{Execution, Lookup, Workers};
use rustc_hash::FxHashMap;
use std::collections::BTreeSet;

fn lookup(cache: &Option<OutcomeCache>, files: &[String], need_facts: bool) -> Lookup {
    match cache.as_ref() {
        Some(store) if need_facts => store.lookup_fast_batch(files),
        Some(store) => store.lookup_fast_light_batch(files),
        None => (FxHashMap::default(), files.to_vec()),
    }
}

fn seed_cached_app(root: &Path) -> Outcome {
    fs::write(root.join("app.py"), "import os\n").unwrap();
    let mut checked = CheckedOutcome::new(vec![Finding::code("app.py", 1, "STR-1", Severity::Error, "long")]);
    checked.py_imports.push((1, 0, "os".to_string(), Vec::new()));
    let expected = Outcome::checked(checked);
    let mut cache = OutcomeCache::with_cwd_and_fingerprint(root, root, root.join("cache"), "toolchain-a");
    assert!(cache.insert("app.py", expected.clone()));
    assert!(cache.save());
    expected
}

fn opened(root: &Path) -> Option<OutcomeCache> {
    Some(OutcomeCache::with_cwd_and_fingerprint(
        root,
        root,
        root.join("cache"),
        "toolchain-a",
    ))
}

#[test]
fn lookup_loads_facts_when_path_checks_need_them_and_misses_on_corrupt_store() {
    let directory = TestDirectory::new("pristine-engine-cache-lookup");
    let root = directory.path();
    let expected = seed_cached_app(root);
    let reopened = opened(root);
    let files = vec!["app.py".to_string()];

    let (full_hits, full_misses) = lookup(&reopened, &files, true);
    assert!(full_misses.is_empty());
    assert_eq!(full_hits.get("app.py"), Some(&expected));

    let (light_hits, light_misses) = lookup(&reopened, &files, false);
    assert!(light_misses.is_empty());
    let Outcome::Checked(checked) = light_hits.get("app.py").unwrap() else {
        panic!("expected checked light hit");
    };
    assert!(checked.py_imports.is_empty());

    let store_path = reopened.as_ref().unwrap().store_path().to_path_buf();
    fs::write(&store_path, b"corrupt").unwrap();
    let (hits, misses) = lookup(&opened(root), &files, true);
    assert!(hits.is_empty());
    assert_eq!(misses, files);
}

fn write_python_file(root: &Path, name: &str, content: &str) -> String {
    let path = root.join(name);
    fs::write(&path, content).unwrap();
    path.to_string_lossy().into_owned()
}

fn oversized_with_swallowed_exception() -> String {
    let mut source = String::from(
        "import os\n\ndef handle():\n    try:\n        return os.name\n    except Exception:\n        pass\n",
    );
    for index in 0..200 {
        source.push_str(&format!("VALUE_{index} = {index}\n"));
    }
    source
}

fn checked_outcome(outcome: &Outcome) -> &CheckedOutcome {
    let Outcome::Checked(checked) = outcome else {
        panic!("expected checked outcome, got {outcome:?}");
    };
    checked
}

fn finding_ids(outcome: &Outcome) -> BTreeSet<&str> {
    checked_outcome(outcome)
        .findings
        .iter()
        .map(|finding| finding.check_id.as_str())
        .collect()
}

fn run_execution<'a>(root: &'a Path, files: &'a [String]) -> (Execution<'a>, Vec<String>) {
    let cache = opened(root);
    let (outcomes, unchecked) = lookup(&cache, files, false);
    let mut execution = Execution {
        files,
        need_edges: false,
        graph_files: None,
        workers: Workers {
            jobs: 1,
            in_process: true,
        },
        cache_root: Some(root),
        cache,
        outcomes,
    };
    let missed = unchecked.clone();
    execution.inspect_pending(unchecked);
    (execution, missed)
}

#[test]
fn cold_run_caches_checked_files_and_leaves_parse_errors_uncached() {
    let directory = TestDirectory::new("pristine-engine-cold");
    let root = directory.path();
    let oversized_path = write_python_file(root, "oversized.py", &oversized_with_swallowed_exception());
    let broken_path = write_python_file(root, "broken.py", "def broken(:\n");
    let files = vec![oversized_path.clone(), broken_path.clone()];

    let (execution, missed) = run_execution(root, &files);
    assert_eq!(missed, files);
    let ids = finding_ids(&execution.outcomes[&oversized_path]);
    assert!(ids.contains("STR-1") && ids.contains("SAFE-4"), "{ids:?}");
    assert!(
        !checked_outcome(&execution.outcomes[&oversized_path])
            .py_imports
            .is_empty()
    );
    let Outcome::Unchecked(reason) = &execution.outcomes[&broken_path] else {
        panic!("expected syntax error outcome");
    };
    assert!(reason.contains("could not parse as python"), "{reason}");
    assert_eq!(run_execution(root, &files).1, vec![broken_path]);
}

#[test]
fn warm_run_reinspects_only_modified_files() {
    let directory = TestDirectory::new("pristine-engine-warm");
    let root = directory.path();
    let clean_path = write_python_file(root, "clean.py", "import os\nVALUE = os.name\n");
    let target_path = write_python_file(root, "target.py", "VALUE = 1\n");
    let files = vec![clean_path, target_path.clone()];

    let (warmed, initial_misses) = run_execution(root, &files);
    assert_eq!(initial_misses, files);
    assert!(warmed.cache.as_ref().unwrap().store_path().is_file());

    fs::write(&target_path, oversized_with_swallowed_exception()).unwrap();
    let (changed, misses) = run_execution(root, &files);
    assert_eq!(misses, vec![target_path.clone()]);
    let ids = finding_ids(&changed.outcomes[&target_path]);
    assert!(ids.contains("STR-1") && ids.contains("SAFE-4"), "{ids:?}");
    assert!(run_execution(root, &files).1.is_empty());
}
