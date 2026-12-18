use std::fs;
use std::path::{Path, PathBuf};

use crate::services::native_tools::downloader::NativeToolUnavailable;
use crate::services::native_tools::processes::ProcessResult;
use crate::services::osv_scanner::{ScannerResult, scan_lockfile_with};
use crate::services::test_support::TestDirectory;

mod evidence;
mod invocation;
mod validation;

const VULNERABLE: &str = include_str!("../../../../tests/fixtures/audit/vulnerable.json");
const CLEAN: &str = include_str!("../../../../tests/fixtures/audit/clean.json");

fn lockfile(directory: &TestDirectory) -> PathBuf {
    let path = directory.path().join("uv.lock");
    fs::write(&path, "version = 1\n").unwrap();
    path
}

fn diagnostics(lockfile: &Path, packages: usize) -> String {
    format!(
        "Starting filesystem walk for root: /\nScanned {} file and found {} package{}\nEnd status: 0 dirs visited, 1 inodes visited, 1 Extract calls, 576.458µs elapsed, 577µs wall time\n",
        lockfile.to_string_lossy(),
        packages,
        if packages == 1 { "" } else { "s" },
    )
}

fn executable(_: &str) -> Result<String, NativeToolUnavailable> {
    Ok("/fake/osv-scanner".to_string())
}

fn scan_output(lockfile: &Path, stdout: &[u8], stderr: String, returncode: i32) -> ScannerResult {
    let stdout = stdout.to_vec();
    scan_lockfile_with(lockfile, executable, move |_, _, _, _| {
        ProcessResult::new(stdout.clone(), stderr.clone().into_bytes(), Some(returncode), None)
    })
}
