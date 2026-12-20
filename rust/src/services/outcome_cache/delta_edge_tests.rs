use std::fs;
use std::path::Path;

use crate::reports::outcomes::{CheckedOutcome, Outcome};
use crate::services::outcome_cache::OutcomeCache;
use crate::services::outcome_cache::store::{delta_store_path, store_signature};
use crate::services::test_support::TestDirectory;

use super::delta_tests::{checked_with_fact, opened, seed_files};

fn edit_and_insert(cache: &mut OutcomeCache, root: &Path, name: &str, value: usize, tag: &str) {
    fs::write(root.join(name), format!("VALUE = {value}\n")).unwrap();
    assert!(cache.insert(name, checked_with_fact(name, tag)));
}

fn assert_fact(cache: &OutcomeCache, name: &str, tag: &str) {
    assert_eq!(cache.lookup(name), Some(checked_with_fact(name, tag)));
}

#[test]
fn concurrent_delta_deletes_and_local_conflicts_resolve_in_favor_of_local_writes() {
    let directory = TestDirectory::new("pristine-cache-delta-conflicts");
    let root = directory.path();
    let (seeded, _) = seed_files(root, 20);
    let base_path = seeded.store_path().to_path_buf();
    let base_before = store_signature(&base_path).unwrap();

    let mut writer_a = opened(root, "toolchain-a");
    let mut writer_b = opened(root, "toolchain-a");
    fs::remove_file(root.join("file-2.py")).unwrap();
    fs::remove_file(root.join("file-3.py")).unwrap();
    edit_and_insert(&mut writer_b, root, "file-1.py", 101, "b_loses");
    edit_and_insert(&mut writer_b, root, "file-4.py", 404, "b_kept");
    assert!(writer_b.save());

    edit_and_insert(&mut writer_a, root, "file-1.py", 102, "a_wins");
    edit_and_insert(&mut writer_a, root, "file-3.py", 303, "a_recreated");
    assert!(writer_a.save());
    assert_eq!(store_signature(&base_path), Some(base_before));

    let reopened = opened(root, "toolchain-a");
    assert_eq!(reopened.len(), 19);
    assert_eq!(reopened.lookup("file-2.py"), None);
    assert_fact(&reopened, "file-1.py", "a_wins");
    assert_fact(&reopened, "file-3.py", "a_recreated");
    assert_fact(&reopened, "file-4.py", "b_kept");
}

fn edit_range(cache: &mut OutcomeCache, root: &Path, range: std::ops::Range<usize>, offset: usize, prefix: &str) {
    for index in range {
        let name = format!("file-{index}.py");
        edit_and_insert(cache, root, &name, index + offset, &format!("{prefix}_{index}"));
    }
}

#[test]
fn repeated_saves_on_same_instance_transition_across_delta_compaction_and_new_delta() {
    let directory = TestDirectory::new("pristine-cache-delta-repeated");
    let root = directory.path();
    let (mut cache, _) = seed_files(root, 16);
    let base_path = cache.store_path().to_path_buf();
    let delta_path = delta_store_path(&base_path);
    let base_v1 = store_signature(&base_path).unwrap();

    for index in 0..2 {
        edit_range(&mut cache, root, index..index + 1, 100, "d1");
        assert!(cache.save());
        assert_eq!(store_signature(&base_path), Some(base_v1));
        assert!(delta_path.exists());
    }
    edit_range(&mut cache, root, 2..5, 200, "c");
    assert!(cache.save());
    let base_v2 = store_signature(&base_path).unwrap();
    assert_ne!(base_v2, base_v1);
    assert!(!delta_path.exists());

    edit_and_insert(&mut cache, root, "file-5.py", 505, "d2_5");
    assert!(cache.save());
    assert_eq!(store_signature(&base_path), Some(base_v2));
    assert!(delta_path.exists());

    let reopened = opened(root, "toolchain-a");
    assert_fact(&reopened, "file-0.py", "d1_0");
    assert_fact(&reopened, "file-4.py", "c_4");
    assert_fact(&reopened, "file-5.py", "d2_5");
}

#[test]
fn delta_exceeding_byte_cap_compacts_into_base_store() {
    let directory = TestDirectory::new("pristine-cache-delta-byte-cap");
    let root = directory.path();
    let (seeded, _) = seed_files(root, 20);
    let base_path = seeded.store_path().to_path_buf();
    let delta_path = delta_store_path(&base_path);
    let base_before = store_signature(&base_path).unwrap();

    let mut large_checked = CheckedOutcome::new(Vec::new());
    for index in 0..400 {
        large_checked
            .script_specs
            .push((format!("very_long_unique_module_specifier_{index:04}"), index));
    }
    let large_outcome = Outcome::checked(large_checked);

    fs::write(root.join("file-0.py"), "VALUE = 9999\n").unwrap();
    let mut cache = opened(root, "toolchain-a");
    assert!(cache.insert("file-0.py", large_outcome.clone()));
    assert!(cache.save());

    assert_ne!(store_signature(&base_path), Some(base_before));
    assert!(!delta_path.exists());
    let reopened = opened(root, "toolchain-a");
    assert_eq!(reopened.len(), 20);
    assert_eq!(reopened.lookup("file-0.py"), Some(large_outcome));
}
