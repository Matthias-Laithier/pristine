#[cfg(unix)]
use std::io::Read;
use std::path::Path;
#[cfg(unix)]
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::Duration;
#[cfg(unix)]
use std::time::Instant;

#[cfg(unix)]
use std::os::unix::process::CommandExt;

#[cfg(unix)]
#[path = "capture.rs"]
mod capture;

#[cfg(unix)]
use capture::{capture, wait_until};

pub const PROCESS_TIMEOUT_IN_SECONDS: f64 = 300.0;
pub const PROCESS_REAP_TIMEOUT_IN_SECONDS: f64 = 5.0;
pub const OUTPUT_LIMIT_IN_BYTES: usize = 8 * 1024 * 1024;
pub const READ_CHUNK_IN_BYTES: usize = 65_536;
pub const PROCESS_STATUS_INTERVAL: Duration = Duration::from_millis(10);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessResult {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub returncode: Option<i32>,
    pub problem: Option<String>,
}

impl ProcessResult {
    pub fn new(stdout: Vec<u8>, stderr: Vec<u8>, returncode: Option<i32>, problem: Option<String>) -> Self {
        Self {
            stdout,
            stderr,
            returncode,
            problem,
        }
    }
}

pub trait ProcessRunner: Send + Sync {
    fn run(
        &self,
        command: &[String],
        cwd: &Path,
        timeout_in_seconds: f64,
        output_limit_in_bytes: usize,
    ) -> ProcessResult;
}

#[derive(Debug, Clone, Copy, Default)]
pub struct SystemProcessRunner;

pub fn run_process<S: AsRef<str>>(
    command: &[S],
    cwd: &Path,
    timeout_in_seconds: f64,
    output_limit_in_bytes: usize,
) -> ProcessResult {
    let owned: Vec<String> = command.iter().map(|part| part.as_ref().to_string()).collect();
    execute(&owned, cwd, timeout_in_seconds, output_limit_in_bytes)
}

impl ProcessRunner for SystemProcessRunner {
    fn run(
        &self,
        command: &[String],
        cwd: &Path,
        timeout_in_seconds: f64,
        output_limit_in_bytes: usize,
    ) -> ProcessResult {
        execute(command, cwd, timeout_in_seconds, output_limit_in_bytes)
    }
}

#[cfg(unix)]
#[derive(Debug)]
enum GroupSignalError {
    Absent,
    Failed,
}

#[cfg(unix)]
fn wait_for_signal(child: &mut Child) -> Result<ExitStatus, GroupSignalError> {
    match wait_until(child, Instant::now() + Duration::from_secs(1)) {
        Ok(Some(status)) => Ok(status),
        Ok(None) => {
            let _ = child.kill();
            let _ = child.wait();
            Err(GroupSignalError::Failed)
        }
        Err(_) => Err(GroupSignalError::Failed),
    }
}

#[cfg(unix)]
fn diagnostic(child: &mut Child) -> String {
    let mut diagnostic = String::new();
    if let Some(mut stderr) = child.stderr.take() {
        let _ = stderr.read_to_string(&mut diagnostic);
    }
    diagnostic.to_lowercase()
}

#[cfg(unix)]
fn signal_group(process_group: u32, signal: i32) -> Result<(), GroupSignalError> {
    let mut child = Command::new("/bin/kill")
        .arg("-s")
        .arg(if signal == 9 { "KILL" } else { "0" })
        .arg(format!("-{process_group}"))
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|_| GroupSignalError::Failed)?;
    if wait_for_signal(&mut child)?.success() {
        return Ok(());
    }
    match diagnostic(&mut child).contains("no such process") {
        true => Err(GroupSignalError::Absent),
        false => Err(GroupSignalError::Failed),
    }
}

#[cfg(unix)]
fn stop_group(process_group: u32) -> bool {
    !matches!(signal_group(process_group, 9), Ok(()) | Err(GroupSignalError::Absent))
}

#[cfg(unix)]
fn group_absent(process_group: u32) -> bool {
    matches!(signal_group(process_group, 0), Err(GroupSignalError::Absent))
}

fn failure(problem: &str) -> ProcessResult {
    ProcessResult::new(Vec::new(), Vec::new(), None, Some(problem.to_string()))
}

fn execute(command: &[String], cwd: &Path, timeout_in_seconds: f64, output_limit_in_bytes: usize) -> ProcessResult {
    if !timeout_in_seconds.is_finite() || timeout_in_seconds <= 0.0 {
        return failure("native tool process bounds must be positive");
    }
    #[cfg(not(unix))]
    {
        let _ = (command, cwd, output_limit_in_bytes);
        return failure("native tool processes require non-reaping POSIX child status");
    }
    #[cfg(unix)]
    execute_posix(
        command,
        cwd,
        Duration::from_secs_f64(timeout_in_seconds),
        output_limit_in_bytes,
    )
}

#[cfg(unix)]
fn execute_posix(command: &[String], cwd: &Path, timeout: Duration, output_limit: usize) -> ProcessResult {
    let Some((program, arguments)) = command.split_first() else {
        return failure("native tool could not start");
    };
    let mut builder = Command::new(program);
    builder
        .args(arguments)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);
    match builder.spawn() {
        Ok(child) => capture(child, timeout, output_limit),
        Err(_) => failure("native tool could not start"),
    }
}
