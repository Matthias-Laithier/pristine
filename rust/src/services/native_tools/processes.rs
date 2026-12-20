use std::path::Path;
#[cfg(unix)]
use std::process::{Command, Stdio};
#[cfg(unix)]
use std::thread;
use std::time::Duration;
#[cfg(unix)]
use std::time::Instant;

#[cfg(unix)]
use std::os::unix::process::CommandExt;

#[cfg(unix)]
use rustix::io::Errno;
#[cfg(unix)]
use rustix::process::{Pid, Signal, WaitId, WaitIdOptions, kill_process_group, test_kill_process_group, waitid};

#[cfg(unix)]
#[path = "capture.rs"]
mod capture;

#[cfg(unix)]
use capture::capture;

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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GroupSignalError {
    Absent,
    Denied,
    Failed,
}

#[cfg(unix)]
fn process_group_pid(process_group: u32) -> Option<Pid> {
    let raw = i32::try_from(process_group).ok()?;
    let pid = Pid::from_raw(raw)?;
    (!pid.is_init()).then_some(pid)
}

#[cfg(unix)]
fn classify_signal_error(error: Errno) -> GroupSignalError {
    match error {
        Errno::SRCH => GroupSignalError::Absent,
        Errno::PERM => GroupSignalError::Denied,
        _ => GroupSignalError::Failed,
    }
}

#[cfg(unix)]
pub(crate) fn kill_group(process_group: u32) -> Result<(), GroupSignalError> {
    let pid = process_group_pid(process_group).ok_or(GroupSignalError::Failed)?;
    kill_process_group(pid, Signal::KILL).map_err(classify_signal_error)
}

#[cfg(unix)]
pub(crate) fn probe_group(process_group: u32) -> Result<(), GroupSignalError> {
    let pid = process_group_pid(process_group).ok_or(GroupSignalError::Failed)?;
    test_kill_process_group(pid).map_err(classify_signal_error)
}

#[cfg(unix)]
pub(crate) fn group_absent(process_group: u32) -> bool {
    matches!(probe_group(process_group), Err(GroupSignalError::Absent))
}

#[cfg(unix)]
fn poll_exit_once(target: Pid) -> Result<bool, &'static str> {
    let options = WaitIdOptions::EXITED | WaitIdOptions::NOWAIT | WaitIdOptions::NOHANG;
    loop {
        match waitid(WaitId::Pid(target), options) {
            Ok(status) => return Ok(status.is_some()),
            Err(Errno::INTR) => continue,
            Err(_) => return Err("native tool output could not be read"),
        }
    }
}

#[cfg(unix)]
pub(crate) fn observe_exit(pid: u32, deadline: Instant) -> Result<(), &'static str> {
    let Some(target) = process_group_pid(pid) else {
        return Err("native tool output could not be read");
    };
    loop {
        if poll_exit_once(target)? {
            return Ok(());
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err("native tool timed out");
        }
        thread::sleep(PROCESS_STATUS_INTERVAL.min(remaining));
    }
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
