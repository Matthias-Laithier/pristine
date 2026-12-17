use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use crate::services::native_tools::downloader::NativeToolUnavailable;
use crate::services::native_tools::processes::ProcessResult;
use crate::services::osv_scanner::{
    LOCKFILE_LIMIT_IN_BYTES, SCAN_OPTIONS, SCAN_TIMEOUT_IN_SECONDS, scan_evidence, scan_lockfile_with,
};

const VULNERABLE: &str = include_str!("../../../../tests/fixtures/audit/vulnerable.json");
const CLEAN: &str = include_str!("../../../../tests/fixtures/audit/clean.json");
static DIRECTORY_ID: AtomicUsize = AtomicUsize::new(0);

struct TestDirectory {
    path: PathBuf,
}

impl TestDirectory {
    fn new() -> Self {
        let identifier = DIRECTORY_ID.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("pristine-osv-scanner-test-{}-{identifier}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }

    fn lockfile(&self) -> PathBuf {
        let path = self.path.join("uv.lock");
        fs::write(&path, "version = 1\n").unwrap();
        path
    }
}

impl Drop for TestDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn diagnostics(lockfile: &Path, packages: usize) -> String {
    format!(
        "Starting filesystem walk for root: /\nScanned {} file and found {} package{}\nEnd status: 0 dirs visited, 1 inodes visited, 1 Extract calls, 576.458µs elapsed, 577µs wall time\n",
        lockfile.to_string_lossy(),
        packages,
        if packages == 1 { "" } else { "s" },
    )
}

#[test]
fn native_invocation_preserves_json_target_options_and_cleanup() {
    let directory = TestDirectory::new();
    let lockfile = directory.lockfile().canonicalize().unwrap();
    let commands = Arc::new(Mutex::new(Vec::new()));
    let working_directories = Arc::new(Mutex::new(Vec::new()));
    let runner_commands = commands.clone();
    let runner_directories = working_directories.clone();
    let expected_lockfile = lockfile.clone();
    let result = scan_lockfile_with(
        directory.path(),
        |name| {
            assert_eq!(name, "osv-scanner");
            Ok("/fake/osv-scanner".to_string())
        },
        move |command, cwd, timeout, limit| {
            assert_eq!(timeout, SCAN_TIMEOUT_IN_SECONDS);
            assert_eq!(limit, 8 * 1024 * 1024);
            assert_eq!(command[0], "/fake/osv-scanner");
            assert_eq!(command[1..12], SCAN_OPTIONS);
            assert_eq!(command[command.len() - 4], "--config");
            assert_eq!(command[command.len() - 2], "--lockfile");
            assert_eq!(
                command[command.len() - 1],
                format!(":{}", expected_lockfile.to_string_lossy())
            );
            let config = PathBuf::from(&command[command.len() - 3]);
            assert_eq!(fs::read(&config).unwrap(), b"");
            assert_eq!(config.parent().unwrap(), cwd);
            runner_commands.lock().unwrap().push(command.to_vec());
            runner_directories.lock().unwrap().push(cwd.to_path_buf());
            ProcessResult::new(
                VULNERABLE.as_bytes().to_vec(),
                diagnostics(&expected_lockfile, 2).into_bytes(),
                Some(1),
                None,
            )
        },
    );
    assert_eq!(result.stdout, VULNERABLE);
    assert_eq!(result.returncode, Some(1));
    assert_eq!(result.problem, None);
    assert_eq!(result.target_path.as_deref(), lockfile.to_str());
    assert_eq!(result.extracted_packages, Some(2));
    assert_eq!(commands.lock().unwrap().len(), 1);
    assert!(!working_directories.lock().unwrap()[0].exists());
}

#[test]
fn clean_and_failed_exit_statuses_are_classified() {
    let directory = TestDirectory::new();
    let lockfile = directory.lockfile().canonicalize().unwrap();
    let clean = scan_lockfile_with(
        &lockfile,
        |_| Ok("/fake/osv-scanner".to_string()),
        |_, _, _, _| {
            ProcessResult::new(
                CLEAN.as_bytes().to_vec(),
                diagnostics(&lockfile, 1).into_bytes(),
                Some(0),
                None,
            )
        },
    );
    assert_eq!(clean.problem, None);
    assert_eq!(clean.extracted_packages, Some(1));

    let failed = scan_lockfile_with(
        &lockfile,
        |_| Ok("/fake/osv-scanner".to_string()),
        |_, _, _, _| ProcessResult::new(Vec::new(), b"No package sources found".to_vec(), Some(127), None),
    );
    assert_eq!(failed.returncode, Some(127));
    assert_eq!(failed.problem.as_deref(), Some("osv-scanner exited with code 127"));
}

#[test]
fn invalid_utf8_and_process_failures_are_never_clean() {
    let directory = TestDirectory::new();
    let lockfile = directory.lockfile().canonicalize().unwrap();
    let invalid = scan_lockfile_with(
        &lockfile,
        |_| Ok("/fake/osv-scanner".to_string()),
        |_, _, _, _| ProcessResult::new(vec![0xff], diagnostics(&lockfile, 1).into_bytes(), Some(0), None),
    );
    assert_eq!(invalid.stdout, "�");
    assert_eq!(invalid.problem.as_deref(), Some("osv-scanner output is not UTF-8"));
    assert_eq!(invalid.extracted_packages, Some(1));

    let timeout = scan_lockfile_with(
        &lockfile,
        |_| Ok("/fake/osv-scanner".to_string()),
        |_, _, _, _| ProcessResult::new(Vec::new(), Vec::new(), None, Some("native tool timed out".to_string())),
    );
    assert_eq!(timeout.problem.as_deref(), Some("osv-scanner timed out"));
}

#[test]
fn diagnostic_gaps_retain_findings_but_fail_verification() {
    let directory = TestDirectory::new();
    let lockfile = directory.lockfile().canonicalize().unwrap();
    let valid = diagnostics(&lockfile, 2);
    let cases = vec![
        valid.replacen("Scanned", "Extraction ledger unavailable\nScanned", 1),
        valid.replace(&lockfile.to_string_lossy().into_owned(), "/other/uv.lock"),
        valid.replace("0 dirs visited, 1 inodes visited", "1 dirs visited, 2 inodes visited"),
        valid.replacen("End status:", "Warning: database is unavailable\nEnd status:", 1),
        diagnostics(&lockfile, 0),
    ];
    for stderr in cases {
        let (problem, packages) = scan_evidence(Some(1), &stderr, &lockfile);
        assert_eq!(
            problem.as_deref(),
            Some("osv-scanner reported an incomplete or unrecognized scan diagnostic")
        );
        assert_eq!(packages, None);
    }

    let stderr = valid.replacen("End status:", "Filtered 1 package\nEnd status:", 1);
    let result = scan_lockfile_with(
        &lockfile,
        |_| Ok("/fake/osv-scanner".to_string()),
        move |_, _, _, _| {
            ProcessResult::new(
                VULNERABLE.as_bytes().to_vec(),
                stderr.clone().into_bytes(),
                Some(1),
                None,
            )
        },
    );
    assert_eq!(result.stdout, VULNERABLE);
    assert_eq!(result.returncode, Some(1));
    assert_eq!(result.extracted_packages, None);
    assert!(result.problem.unwrap().contains("unrecognized scan diagnostic"));
}

#[test]
fn diagnostic_duration_forms_match_the_native_contract() {
    let lockfile = Path::new("/fixtures/uv.lock");
    let stderr = "Starting filesystem walk for root: /\nScanned /fixtures/uv.lock file and found 1 package\nEnd status: 0 dirs visited, 1 inodes visited, 1 Extract calls, 1h2m3.5s4ms5µs6ns elapsed, 7s wall time\n";
    assert_eq!(scan_evidence(Some(0), stderr, lockfile), (None, Some(1)));
    assert_eq!(
        scan_evidence(Some(0), "", lockfile).0.as_deref(),
        Some("osv-scanner reported an incomplete or unrecognized scan diagnostic")
    );
}

#[test]
fn unsupported_inputs_never_resolve_or_launch() {
    let directory = TestDirectory::new();
    let wrong = directory.path().join("pyproject.toml");
    fs::write(&wrong, "").unwrap();
    let original = directory.lockfile();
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
        let result = scan_lockfile_with(
            path,
            |_| -> Result<String, NativeToolUnavailable> { panic!("invalid input resolved a tool") },
            |_, _, _, _| panic!("invalid input launched a process"),
        );
        assert!(result.problem.is_some(), "{}", path.display());
        assert_eq!(result.returncode, None);
        assert_eq!(result.target_path, None);
    }
}

#[test]
fn provisioning_failure_is_an_owned_scanner_result() {
    let directory = TestDirectory::new();
    let lockfile = directory.lockfile();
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
