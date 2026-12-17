use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

use regex::Regex;

use crate::services::native_tools::downloader::NativeToolUnavailable;
use crate::services::native_tools::processes::{ProcessResult, run_process};
use crate::services::native_tools::resolver::resolve_tool;

pub const SCAN_TIMEOUT_IN_SECONDS: f64 = 300.0;
pub const OUTPUT_LIMIT_IN_BYTES: usize = 8 * 1024 * 1024;
pub const LOCKFILE_LIMIT_IN_BYTES: u64 = 8 * 1024 * 1024;
pub const PATH_LIMIT_IN_BYTES: usize = 4096;
pub const EXPECTED_DIAGNOSTIC_LINES: usize = 3;
pub const SCAN_OPTIONS: [&str; 11] = [
    "scan",
    "source",
    "--format=json",
    "--all-packages",
    "--all-vulns",
    "--no-ignore",
    "--no-resolve",
    "--no-call-analysis=all",
    "--x-no-default-plugins",
    "--x-plugins=python/uvlock",
    "--verbosity=info",
];
const DIAGNOSTIC_PROBLEM: &str = "osv-scanner reported an incomplete or unrecognized scan diagnostic";
const WALK_END_PATTERN: &str = r"^End status: 0 dirs visited, 1 inodes visited, 1 Extract calls, (?:\d+(?:\.\d+)?(?:ns|µs|ms|s|m|h))+ elapsed, (?:\d+(?:\.\d+)?(?:ns|µs|ms|s|m|h))+ wall time$";
static TEMPORARY_ID: AtomicU64 = AtomicU64::new(0);
static WALK_END: OnceLock<Regex> = OnceLock::new();

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScannerResult {
    pub stdout: String,
    pub returncode: Option<i32>,
    pub problem: Option<String>,
    pub target_path: Option<String>,
    pub extracted_packages: Option<usize>,
}

impl ScannerResult {
    pub fn failure(problem: impl Into<String>) -> Self {
        Self {
            stdout: String::new(),
            returncode: None,
            problem: Some(problem.into()),
            target_path: None,
            extracted_packages: None,
        }
    }
}

#[derive(Debug)]
enum ValidationError {
    Stopped(&'static str),
    Input,
}

fn symlink(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|metadata| metadata.file_type().is_symlink())
        .unwrap_or(false)
}

#[cfg(unix)]
fn path_bytes(path: &Path) -> usize {
    use std::os::unix::ffi::OsStrExt;
    path.as_os_str().as_bytes().len()
}

#[cfg(not(unix))]
fn path_bytes(path: &Path) -> usize {
    path.as_os_str().to_string_lossy().len()
}

fn printable_path(path: &Path) -> bool {
    path.to_str().is_some_and(|path| {
        path.chars()
            .all(|character| character == ' ' || (!character.is_control() && !character.is_whitespace()))
    })
}

fn validated_lockfile(path: &Path) -> Result<PathBuf, ValidationError> {
    if symlink(path) {
        return Err(ValidationError::Stopped("symlink audit paths are not supported"));
    }
    let lockfile = if fs::metadata(path).map(|meta| meta.is_dir()).unwrap_or(false) {
        path.join("uv.lock")
    } else {
        path.to_path_buf()
    };
    if lockfile.file_name().and_then(|name| name.to_str()) != Some("uv.lock") {
        return Err(ValidationError::Stopped("only a root uv.lock file is supported"));
    }
    if symlink(&lockfile) {
        return Err(ValidationError::Stopped("symlink uv.lock files are not supported"));
    }
    let resolved = lockfile.canonicalize().map_err(|_| ValidationError::Input)?;
    if path_bytes(&resolved) > PATH_LIMIT_IN_BYTES || !printable_path(&resolved) {
        return Err(ValidationError::Stopped("the lockfile path exceeds supported bounds"));
    }
    let metadata = fs::metadata(&resolved).map_err(|_| ValidationError::Input)?;
    if !metadata.file_type().is_file() {
        return Err(ValidationError::Stopped("uv.lock must be a regular file"));
    }
    if metadata.len() > LOCKFILE_LIMIT_IN_BYTES {
        return Err(ValidationError::Stopped("uv.lock exceeds the scanner input limit"));
    }
    Ok(resolved)
}

pub fn scan_evidence(returncode: Option<i32>, stderr: &str, lockfile: &Path) -> (Option<String>, Option<usize>) {
    if returncode != Some(0) && returncode != Some(1) {
        let code = returncode
            .map(|code| code.to_string())
            .unwrap_or_else(|| "None".to_string());
        return (Some(format!("osv-scanner exited with code {code}")), None);
    }
    let lines: Vec<&str> = stderr.lines().collect();
    if lines.len() != EXPECTED_DIAGNOSTIC_LINES || lines.first() != Some(&"Starting filesystem walk for root: /") {
        return (Some(DIAGNOSTIC_PROBLEM.to_string()), None);
    }
    let pattern = format!(
        r"^Scanned {} file and found ([1-9][0-9]{{0,8}}) packages?$",
        regex::escape(&lockfile.to_string_lossy())
    );
    let extraction = Regex::new(&pattern).ok().and_then(|regex| {
        regex
            .captures(lines[1])
            .and_then(|captures| captures.get(1))
            .and_then(|matched| matched.as_str().parse::<usize>().ok())
    });
    let walk_end = WALK_END.get_or_init(|| Regex::new(WALK_END_PATTERN).expect("valid scanner diagnostic regex"));
    match extraction {
        Some(packages) if walk_end.is_match(lines[2]) => (None, Some(packages)),
        _ => (Some(DIAGNOSTIC_PROBLEM.to_string()), None),
    }
}

fn scanner_result(result: ProcessResult, lockfile: &Path) -> ScannerResult {
    let ProcessResult {
        stdout,
        stderr,
        returncode,
        problem,
    } = result;
    let mut problem = problem.map(|problem| problem.replace("native tool", "osv-scanner"));
    let (stdout, stderr) = match (std::str::from_utf8(&stdout), std::str::from_utf8(&stderr)) {
        (Ok(stdout), Ok(stderr)) => (stdout.to_string(), stderr.to_string()),
        _ => {
            if problem.as_deref().unwrap_or_default().is_empty() {
                problem = Some("osv-scanner output is not UTF-8".to_string());
            }
            (
                String::from_utf8_lossy(&stdout).into_owned(),
                String::from_utf8_lossy(&stderr).into_owned(),
            )
        }
    };
    let (diagnostic_problem, package_count) = scan_evidence(returncode, &stderr, lockfile);
    if problem.as_deref().unwrap_or_default().is_empty() {
        problem = diagnostic_problem;
    }
    ScannerResult {
        stdout,
        returncode,
        problem,
        target_path: Some(lockfile.to_string_lossy().into_owned()),
        extracted_packages: package_count,
    }
}

struct TempDirectory {
    path: PathBuf,
}

impl TempDirectory {
    fn new() -> std::io::Result<Self> {
        for _ in 0..100 {
            let identifier = TEMPORARY_ID.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!("pristine-osv-{}-{identifier}", std::process::id()));
            #[cfg(unix)]
            let created = {
                use std::os::unix::fs::DirBuilderExt;
                fs::DirBuilder::new().mode(0o700).create(&path)
            };
            #[cfg(not(unix))]
            let created = fs::create_dir(&path);
            match created {
                Ok(()) => return Ok(Self { path }),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
        }
        Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "temporary directory namespace exhausted",
        ))
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

pub fn scan_lockfile_with<F, R>(path: &Path, resolver: F, runner: R) -> ScannerResult
where
    F: Fn(&str) -> Result<String, NativeToolUnavailable>,
    R: Fn(&[String], &Path, f64, usize) -> ProcessResult,
{
    if !cfg!(unix) {
        return ScannerResult::failure("the native scanner boundary requires POSIX process control");
    }
    let lockfile = match validated_lockfile(path) {
        Ok(lockfile) => lockfile,
        Err(ValidationError::Stopped(problem)) => return ScannerResult::failure(problem),
        Err(ValidationError::Input) => {
            return ScannerResult::failure("the scanner could not read uv.lock or prepare its input");
        }
    };
    let executable = match resolver("osv-scanner") {
        Ok(executable) => executable,
        Err(error) => return ScannerResult::failure(error.0),
    };
    let directory = match TempDirectory::new() {
        Ok(directory) => directory,
        Err(_) => {
            return ScannerResult::failure("the scanner could not read uv.lock or prepare its input");
        }
    };
    let config = directory.path().join("empty.toml");
    if fs::File::create(&config).is_err() {
        return ScannerResult::failure("the scanner could not read uv.lock or prepare its input");
    }
    let mut command = vec![executable];
    command.extend(SCAN_OPTIONS.iter().map(|option| option.to_string()));
    command.push("--config".to_string());
    command.push(config.to_string_lossy().into_owned());
    command.push("--lockfile".to_string());
    command.push(format!(":{}", lockfile.to_string_lossy()));
    let result = runner(
        &command,
        directory.path(),
        SCAN_TIMEOUT_IN_SECONDS,
        OUTPUT_LIMIT_IN_BYTES,
    );
    scanner_result(result, &lockfile)
}

pub fn scan_lockfile(path: &Path) -> ScannerResult {
    scan_lockfile_with(path, resolve_tool, |command, cwd, timeout, limit| {
        run_process(command, cwd, timeout, limit)
    })
}

#[cfg(test)]
mod tests;
