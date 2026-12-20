use std::sync::{Arc, Mutex};

use super::*;
use crate::services::osv_scanner::{SCAN_OPTIONS, SCAN_TIMEOUT_IN_SECONDS};

fn check_invocation(command: &[String], cwd: &Path, timeout: f64, limit: usize, expected: &Path) {
    assert_eq!(timeout, SCAN_TIMEOUT_IN_SECONDS);
    assert_eq!(limit, 8 * 1024 * 1024);
    assert_eq!(command[0], "/fake/osv-scanner");
    assert_eq!(command[1..12], SCAN_OPTIONS);
    assert_eq!(command[command.len() - 4], "--config");
    assert_eq!(command[command.len() - 2], "--lockfile");
    assert_eq!(command[command.len() - 1], format!(":{}", expected.to_string_lossy()));
    let config = PathBuf::from(&command[command.len() - 3]);
    assert_eq!(fs::read(&config).unwrap(), b"");
    assert_eq!(config.parent().unwrap(), cwd);
}

#[test]
fn native_invocation_preserves_json_target_options_and_cleanup() {
    let directory = TestDirectory::new("pristine-osv-scanner-test");
    let lockfile = lockfile(&directory).canonicalize().unwrap();
    let commands = Arc::new(Mutex::new(Vec::new()));
    let working_directories = Arc::new(Mutex::new(Vec::new()));
    let runner_commands = commands.clone();
    let runner_directories = working_directories.clone();
    let expected_lockfile = lockfile.clone();
    let result = scan_lockfile_with(directory.path(), executable, move |command, cwd, timeout, limit| {
        check_invocation(command, cwd, timeout, limit, &expected_lockfile);
        runner_commands.lock().unwrap().push(command.to_vec());
        runner_directories.lock().unwrap().push(cwd.to_path_buf());
        ProcessResult::new(
            VULNERABLE.as_bytes().to_vec(),
            diagnostics(&expected_lockfile, 2).into_bytes(),
            Some(1),
            None,
        )
    });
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
    let directory = TestDirectory::new("pristine-osv-scanner-test");
    let lockfile = lockfile(&directory).canonicalize().unwrap();
    let clean = scan_output(&lockfile, CLEAN.as_bytes(), diagnostics(&lockfile, 1), 0);
    assert_eq!(clean.problem, None);
    assert_eq!(clean.extracted_packages, Some(1));
    let failed = scan_output(&lockfile, b"", "No package sources found".to_string(), 127);
    assert_eq!(failed.returncode, Some(127));
    assert_eq!(failed.problem.as_deref(), Some("osv-scanner exited with code 127"));
}

#[test]
fn invalid_utf8_and_process_failures_are_never_clean() {
    let directory = TestDirectory::new("pristine-osv-scanner-test");
    let lockfile = lockfile(&directory).canonicalize().unwrap();
    let invalid = scan_output(&lockfile, &[0xff], diagnostics(&lockfile, 1), 0);
    assert_eq!(invalid.stdout, "�");
    assert_eq!(invalid.problem.as_deref(), Some("osv-scanner output is not UTF-8"));
    assert_eq!(invalid.extracted_packages, Some(1));
    let timeout = scan_lockfile_with(&lockfile, executable, |_, _, _, _| {
        ProcessResult::new(Vec::new(), Vec::new(), None, Some("native tool timed out".to_string()))
    });
    assert_eq!(timeout.problem.as_deref(), Some("osv-scanner timed out"));
}
