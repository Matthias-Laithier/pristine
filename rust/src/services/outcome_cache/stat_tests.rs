use std::fs;

use rustc_hash::FxHashMap;

use super::entries::StatSignature;
use super::stats::file_stat_signature;
use crate::files::paths::FileStat;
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
