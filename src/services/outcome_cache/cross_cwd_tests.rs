use std::fs;
use std::path::Path;

use crate::engine::inspect_file;
use crate::reports::outcomes::Outcome;
use crate::services::outcome_cache::OutcomeCache;
use crate::services::test_support::TestDirectory;

use super::directory_tests::{outcome_for, with_current_dir};

const CLONE_SAMPLE: &str = "\
def compute(values):
    total = 0
    for item in values:
        if item > 0:
            total += item * 2
        else:
            total -= item
    return total
";

fn cached_or_inspect(root: &Path, shown_path: &str) -> Outcome {
    let mut cache = OutcomeCache::with_fingerprint(root, root.join("cache"), "toolchain-a");
    if let Some(hit) = cache.lookup_fast(shown_path) {
        return hit;
    }
    let fresh = inspect_file(shown_path);
    assert!(cache.insert(shown_path, fresh.clone()));
    assert!(cache.save());
    fresh
}

#[test]
fn warming_tests_from_root_preserves_cold_parity_inside_tests_both_directions() {
    let directory = TestDirectory::new("pristine-cache-tests-parity");
    let root = directory.path();
    fs::create_dir_all(root.join("tests")).unwrap();
    fs::write(root.join("tests/dup.py"), CLONE_SAMPLE).unwrap();

    let cold_root = with_current_dir(root, || inspect_file("tests/dup.py"));
    let cold_sub = with_current_dir(&root.join("tests"), || inspect_file("dup.py"));
    assert_ne!(cold_root, cold_sub);

    let warm_root = with_current_dir(root, || cached_or_inspect(root, "tests/dup.py"));
    let after_root_sub = with_current_dir(&root.join("tests"), || cached_or_inspect(root, "dup.py"));
    let warm_sub = with_current_dir(&root.join("tests"), || cached_or_inspect(root, "dup.py"));
    let warm_root_again = with_current_dir(root, || cached_or_inspect(root, "tests/dup.py"));

    assert_eq!(warm_root, cold_root);
    assert_eq!(after_root_sub, cold_sub);
    assert_eq!(warm_sub, cold_sub);
    assert_eq!(warm_root_again, cold_root);
}

#[test]
fn warming_services_from_inside_does_not_poison_root_str6_both_directions() {
    let directory = TestDirectory::new("pristine-cache-services-parity");
    let root = directory.path();
    fs::create_dir_all(root.join("services")).unwrap();
    fs::write(
        root.join("services/client.py"),
        "import httpx\nCLIENT = httpx.AsyncClient()\n",
    )
    .unwrap();

    let cold_sub = with_current_dir(&root.join("services"), || inspect_file("client.py"));
    let cold_root = with_current_dir(root, || inspect_file("services/client.py"));
    assert_ne!(cold_sub, cold_root);

    let warm_sub = with_current_dir(&root.join("services"), || cached_or_inspect(root, "client.py"));
    let after_sub_root = with_current_dir(root, || cached_or_inspect(root, "services/client.py"));
    let warm_root = with_current_dir(root, || cached_or_inspect(root, "services/client.py"));
    let warm_sub_again = with_current_dir(&root.join("services"), || cached_or_inspect(root, "client.py"));

    assert_eq!(warm_sub, cold_sub);
    assert_eq!(after_sub_root, cold_root);
    assert_eq!(warm_root, cold_root);
    assert_eq!(warm_sub_again, cold_sub);
}

#[test]
fn sibling_absolute_scan_under_tests_ancestor_does_not_poison_repo_root() {
    let directory = TestDirectory::new("pristine-cache-ancestor-tests");
    let base = directory.path();
    let repo = base.join("tests/myrepo");
    let sibling = base.join("sibling");
    fs::create_dir_all(&repo).unwrap();
    fs::create_dir_all(&sibling).unwrap();
    let target = repo.join("dup.py");
    fs::write(&target, CLONE_SAMPLE).unwrap();
    let absolute = fs::canonicalize(&target).unwrap().to_string_lossy().into_owned();

    let cold_sibling = with_current_dir(&sibling, || inspect_file(&absolute));
    let cold_repo = with_current_dir(&repo, || inspect_file("dup.py"));
    assert_ne!(cold_sibling, cold_repo);

    let warm_sibling = with_current_dir(&sibling, || cached_or_inspect(&repo, &absolute));
    let after_sibling_repo = with_current_dir(&repo, || cached_or_inspect(&repo, "dup.py"));
    let warm_repo = with_current_dir(&repo, || cached_or_inspect(&repo, "dup.py"));

    assert_eq!(warm_sibling, cold_sibling);
    assert_eq!(after_sibling_repo, cold_repo);
    assert_eq!(warm_repo, cold_repo);
}

#[test]
fn cwd_prefix_collision_and_distinct_spellings_stay_isolated() {
    let directory = TestDirectory::new("pristine-cache-spellings");
    let root = directory.path();
    fs::create_dir_all(root.join("src/src")).unwrap();
    fs::write(root.join("src/app.py"), "OUTER = 1\n").unwrap();
    fs::write(root.join("src/src/app.py"), "INNER = 2\n").unwrap();

    with_current_dir(&root.join("src"), || {
        let mut cache = OutcomeCache::with_fingerprint(root, root.join("cache"), "toolchain-a");
        assert!(cache.insert("app.py", outcome_for("app.py", "outer")));
        assert!(cache.insert("src/app.py", outcome_for("src/app.py", "inner")));
        assert!(cache.save());

        let reopened = OutcomeCache::with_fingerprint(root, root.join("cache"), "toolchain-a");
        assert_eq!(reopened.lookup("app.py"), Some(outcome_for("app.py", "outer")));
        assert_eq!(reopened.lookup("src/app.py"), Some(outcome_for("src/app.py", "inner")));
        assert_eq!(reopened.lookup("./app.py"), None);
    });
}

#[test]
fn parent_cwd_scanning_child_target_root_resolves_against_cwd_not_target_root() {
    let directory = TestDirectory::new("pristine-cache-parent-child");
    let parent = directory.path();
    let child_root = parent.join("app");
    fs::create_dir_all(child_root.join("app")).unwrap();
    fs::write(child_root.join("data.py"), "VALUE = 1\n").unwrap();
    fs::write(child_root.join("app/data.py"), "VALUE = 1\n").unwrap();

    with_current_dir(parent, || {
        let mut cache = OutcomeCache::with_fingerprint(&child_root, child_root.join("cache"), "toolchain-a");
        assert!(cache.insert("app/data.py", outcome_for("app/data.py", "clean")));
        assert!(cache.save());

        let warm = OutcomeCache::with_fingerprint(&child_root, child_root.join("cache"), "toolchain-a");
        assert_eq!(
            warm.lookup_fast("app/data.py"),
            Some(outcome_for("app/data.py", "clean"))
        );

        fs::write(child_root.join("data.py"), "VALUE = 999\n").unwrap();
        let after_edit = OutcomeCache::with_fingerprint(&child_root, child_root.join("cache"), "toolchain-a");
        assert_eq!(after_edit.lookup_fast("app/data.py"), None);
    });
}
