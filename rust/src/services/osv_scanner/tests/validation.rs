use super::*;
use crate::services::osv_scanner::LOCKFILE_LIMIT_IN_BYTES;

fn assert_rejected(path: &Path) {
    let result = scan_lockfile_with(
        path,
        |_| -> Result<String, NativeToolUnavailable> { panic!("invalid input resolved a tool") },
        |_, _, _, _| panic!("invalid input launched a process"),
    );
    assert!(result.problem.is_some(), "{}", path.display());
    assert_eq!(result.returncode, None);
    assert_eq!(result.target_path, None);
}

#[test]
fn unsupported_inputs_never_resolve_or_launch() {
    let directory = TestDirectory::new("pristine-osv-scanner-test");
    let wrong = directory.path().join("pyproject.toml");
    fs::write(&wrong, "").unwrap();
    let original = lockfile(&directory);
    let link = directory.path().join("linked.lock");
    fs::rename(&original, directory.path().join("uv.original")).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(directory.path().join("uv.original"), &original).unwrap();
    let oversized_dir = directory.path().join("oversized");
    fs::create_dir(&oversized_dir).unwrap();
    let oversized = oversized_dir.join("uv.lock");
    fs::File::create(&oversized)
        .unwrap()
        .set_len(LOCKFILE_LIMIT_IN_BYTES + 1)
        .unwrap();
    let nonprintable_dir = directory.path().join("line\nbreak");
    fs::create_dir(&nonprintable_dir).unwrap();
    let nonprintable = nonprintable_dir.join("uv.lock");
    fs::write(&nonprintable, "version = 1\n").unwrap();
    let missing = directory.path().join("missing/uv.lock");
    for path in [&wrong, &original, &oversized, &nonprintable, &missing, &link] {
        assert_rejected(path);
    }
}

#[test]
fn provisioning_failure_is_an_owned_scanner_result() {
    let directory = TestDirectory::new("pristine-osv-scanner-test");
    let lockfile = lockfile(&directory);
    let result = scan_lockfile_with(
        &lockfile,
        |_| {
            Err(NativeToolUnavailable(
                "osv-scanner provisioning is unavailable".to_string(),
            ))
        },
        |_, _, _, _| panic!("missing scanner launched a process"),
    );
    assert_eq!(
        result.problem.as_deref(),
        Some("osv-scanner provisioning is unavailable")
    );
    assert_eq!(result.returncode, None);
}
