use std::io::Read;
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError, SyncSender};
use std::thread;
use std::time::{Duration, Instant};

#[cfg(unix)]
use std::os::unix::process::{CommandExt, ExitStatusExt};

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

enum StreamEvent {
    Chunk(usize, Vec<u8>),
    Eof,
    Failed,
}

fn read_stream<R: Read + Send + 'static>(
    mut stream: R,
    identifier: usize,
    sender: SyncSender<StreamEvent>,
) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        let mut buffer = [0u8; READ_CHUNK_IN_BYTES];
        loop {
            match stream.read(&mut buffer) {
                Ok(0) => {
                    let _ = sender.send(StreamEvent::Eof);
                    break;
                }
                Ok(count) => {
                    if sender
                        .send(StreamEvent::Chunk(identifier, buffer[..count].to_vec()))
                        .is_err()
                    {
                        break;
                    }
                }
                Err(_) => {
                    let _ = sender.send(StreamEvent::Failed);
                    break;
                }
            }
        }
    })
}

fn returncode(status: ExitStatus) -> i32 {
    if let Some(code) = status.code() {
        return code;
    }
    #[cfg(unix)]
    if let Some(signal) = status.signal() {
        return -signal;
    }
    -1
}

fn wait_until(child: &mut Child, deadline: Instant) -> Result<Option<ExitStatus>, std::io::Error> {
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Some(status));
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Ok(None);
        }
        thread::sleep(PROCESS_STATUS_INTERVAL.min(remaining));
    }
}

#[cfg(unix)]
#[derive(Debug)]
enum GroupSignalError {
    Absent,
    Denied,
    Failed,
}

#[cfg(unix)]
fn signal_group(process_group: u32, signal: i32) -> Result<(), GroupSignalError> {
    let signal = if signal == 9 { "KILL" } else { "0" };
    let mut child = Command::new("/bin/kill")
        .arg("-s")
        .arg(signal)
        .arg(format!("-{process_group}"))
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|_| GroupSignalError::Failed)?;
    let status = match wait_until(&mut child, Instant::now() + Duration::from_secs(1)) {
        Ok(Some(status)) => status,
        Ok(None) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(GroupSignalError::Failed);
        }
        Err(_) => return Err(GroupSignalError::Failed),
    };
    if status.success() {
        return Ok(());
    }
    let mut diagnostic = String::new();
    if let Some(mut stderr) = child.stderr.take() {
        let _ = stderr.read_to_string(&mut diagnostic);
    }
    let diagnostic = diagnostic.to_lowercase();
    if diagnostic.contains("no such process") {
        Err(GroupSignalError::Absent)
    } else if diagnostic.contains("not permitted") || diagnostic.contains("not owner") {
        Err(GroupSignalError::Denied)
    } else {
        Err(GroupSignalError::Failed)
    }
}

#[cfg(unix)]
fn stop_group(process_group: u32) -> bool {
    !matches!(signal_group(process_group, 9), Ok(()) | Err(GroupSignalError::Absent))
}

#[cfg(not(unix))]
fn stop_group(_process_group: u32) -> bool {
    true
}

#[cfg(unix)]
fn group_absent(process_group: u32) -> bool {
    matches!(signal_group(process_group, 0), Err(GroupSignalError::Absent))
}

#[cfg(not(unix))]
fn group_absent(_process_group: u32) -> bool {
    false
}

fn execute(command: &[String], cwd: &Path, timeout_in_seconds: f64, output_limit_in_bytes: usize) -> ProcessResult {
    if !timeout_in_seconds.is_finite() || timeout_in_seconds <= 0.0 {
        return ProcessResult::new(
            Vec::new(),
            Vec::new(),
            None,
            Some("native tool process bounds must be positive".to_string()),
        );
    }
    #[cfg(not(unix))]
    {
        let _ = (command, cwd, output_limit_in_bytes);
        return ProcessResult::new(
            Vec::new(),
            Vec::new(),
            None,
            Some("native tool processes require non-reaping POSIX child status".to_string()),
        );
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
        return ProcessResult::new(
            Vec::new(),
            Vec::new(),
            None,
            Some("native tool could not start".to_string()),
        );
    };
    let mut builder = Command::new(program);
    builder
        .args(arguments)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);
    let child = match builder.spawn() {
        Ok(child) => child,
        Err(_) => {
            return ProcessResult::new(
                Vec::new(),
                Vec::new(),
                None,
                Some("native tool could not start".to_string()),
            );
        }
    };
    capture(child, timeout, output_limit)
}

#[cfg(unix)]
fn capture(mut child: Child, timeout: Duration, output_limit: usize) -> ProcessResult {
    let pid = child.id();
    let deadline = Instant::now() + timeout;
    let Some(stdout) = child.stdout.take() else {
        stop_group(pid);
        let _ = wait_until(&mut child, Instant::now() + Duration::from_secs(5));
        return ProcessResult::new(
            Vec::new(),
            Vec::new(),
            None,
            Some("native tool output could not be read".to_string()),
        );
    };
    let Some(stderr) = child.stderr.take() else {
        stop_group(pid);
        let _ = wait_until(&mut child, Instant::now() + Duration::from_secs(5));
        return ProcessResult::new(
            Vec::new(),
            Vec::new(),
            None,
            Some("native tool output could not be read".to_string()),
        );
    };
    let (sender, receiver) = mpsc::sync_channel(16);
    let first = read_stream(stdout, 0, sender.clone());
    let second = read_stream(stderr, 1, sender);
    let mut buffers: [Vec<u8>; 2] = [Vec::new(), Vec::new()];
    let mut open_streams = 2;
    let mut problem = None;
    let mut status = None;
    while open_streams > 0 && problem.is_none() {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            problem = Some("native tool timed out".to_string());
            break;
        }
        match receiver.recv_timeout(remaining) {
            Ok(StreamEvent::Chunk(identifier, chunk)) => {
                let used = buffers[0].len() + buffers[1].len();
                if chunk.len() > output_limit.saturating_sub(used) {
                    problem = Some("native tool exceeded the output limit".to_string());
                    break;
                }
                buffers[identifier].extend_from_slice(&chunk);
            }
            Ok(StreamEvent::Eof) => open_streams -= 1,
            Ok(StreamEvent::Failed) | Err(RecvTimeoutError::Disconnected) => {
                problem = Some("native tool output could not be read".to_string());
            }
            Err(RecvTimeoutError::Timeout) => {
                problem = Some("native tool timed out".to_string());
            }
        }
    }
    if problem.is_none() {
        match wait_until(&mut child, deadline) {
            Ok(Some(exit)) => status = Some(exit),
            Ok(None) => problem = Some("native tool timed out".to_string()),
            Err(_) => problem = Some("native tool output could not be read".to_string()),
        }
    }
    let group_failed = stop_group(pid);
    if status.is_none() {
        let reap_deadline = Instant::now() + Duration::from_secs_f64(PROCESS_REAP_TIMEOUT_IN_SECONDS);
        match wait_until(&mut child, reap_deadline) {
            Ok(Some(exit)) => status = Some(exit),
            Ok(None) | Err(_) => {
                if problem.is_none() {
                    problem = Some("native tool process could not be reaped".to_string());
                }
            }
        }
    }
    if group_failed && !group_absent(pid) && problem.is_none() {
        problem = Some("native tool process could not be reaped".to_string());
    }
    drop(receiver);
    if open_streams == 0 {
        let _ = first.join();
        let _ = second.join();
    }
    ProcessResult::new(buffers[0].clone(), buffers[1].clone(), status.map(returncode), problem)
}
