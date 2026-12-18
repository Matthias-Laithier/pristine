use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Barrier};

use super::*;
use crate::services::native_tools::artifacts::cached_executable;
use crate::services::test_support::TestDirectory;

#[test]
fn artifact_cache_verifies_checksum_mode_and_offline_reuse() {
    let directory = TestDirectory::new("pristine-native-tools-test");
    let root = directory.path().join("private-cache");
    let downloads = AtomicUsize::new(0);
    let executable = cached(&root, |_| {
        downloads.fetch_add(1, Ordering::Relaxed);
        Ok(b"abc".to_vec())
    })
    .unwrap();
    assert_eq!(fs::read(&executable).unwrap(), b"abc");
    assert_eq!(downloads.load(Ordering::Relaxed), 1);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(fs::metadata(&root).unwrap().permissions().mode() & 0o777, 0o700);
        assert_eq!(fs::metadata(&executable).unwrap().permissions().mode() & 0o777, 0o700);
    }
    assert_eq!(
        cached(&root, |_| panic!("verified cache attempted a download")).unwrap(),
        executable
    );
    fs::write(&executable, b"ab").unwrap();
    let error = cached(&root, |_| panic!("corrupt cache attempted a download")).unwrap_err();
    assert!(error.0.contains("cache is corrupt"));
    assert_eq!(fs::read(executable).unwrap(), b"ab");
}

#[test]
fn failed_provision_leaves_no_executable_or_temporary() {
    let directory = TestDirectory::new("pristine-native-tools-test");
    let root = directory.path().join("private-cache");
    let error = cached(&root, |_| Ok(b"different".to_vec())).unwrap_err();
    assert!(error.0.contains("release checksum failed"));
    assert_eq!(fs::read_dir(&root).unwrap().count(), 0);
    let invalid = ReleaseArtifact::new("Darwin", "arm64", FIXTURE_URL, "../outside");
    let other = directory.path().join("other-cache");
    let error = cached_executable(&invalid, &other, |_| Ok(b"abc".to_vec())).unwrap_err();
    assert!(error.0.contains("pin is invalid"));
    assert!(!other.exists());
}

#[cfg(unix)]
#[test]
fn unsafe_cache_entries_are_refused_before_download() {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt, symlink};

    let directory = TestDirectory::new("pristine-native-tools-test");
    let root = directory.path().join("private-cache");
    fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
    symlink(directory.path().join("missing"), root.join(FIXTURE_DIGEST)).unwrap();
    let error = cached(&root, |_| panic!("unsafe cache attempted a download")).unwrap_err();
    assert!(error.0.contains("cache entry is unsafe"));
    fs::remove_file(root.join(FIXTURE_DIGEST)).unwrap();
    fs::set_permissions(&root, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(cached(&root, |_| Ok(b"abc".to_vec())).is_err());
}

fn cached_after_barrier(root: &Path, barrier: &Barrier) -> Result<String, NativeToolUnavailable> {
    cached(root, |_| {
        barrier.wait();
        Ok(b"abc".to_vec())
    })
}

#[test]
fn concurrent_first_use_publishes_one_complete_executable() {
    let directory = TestDirectory::new("pristine-native-tools-test");
    let root = Arc::new(directory.path().join("private-cache"));
    let barrier = Arc::new(Barrier::new(2));
    let handles: Vec<_> = (0..2)
        .map(|_| {
            let root = Arc::clone(&root);
            let barrier = Arc::clone(&barrier);
            std::thread::spawn(move || cached_after_barrier(&root, &barrier))
        })
        .collect();
    let results: Vec<_> = handles.into_iter().map(|handle| handle.join().unwrap()).collect();
    assert_eq!(results.len(), 2);
    assert!(results.iter().all(Result::is_ok));
    assert_eq!(fs::read_dir(root.as_path()).unwrap().count(), 1);
    assert_eq!(fs::read(root.join(FIXTURE_DIGEST)).unwrap(), b"abc");
}
