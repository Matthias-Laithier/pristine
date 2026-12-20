use std::io::Read;
use std::process::{Child, ChildStderr, ChildStdout, ExitStatus};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use super::{
    GroupSignalError, PROCESS_REAP_TIMEOUT_IN_SECONDS, PROCESS_STATUS_INTERVAL, ProcessResult, READ_CHUNK_IN_BYTES,
    failure, group_absent, kill_group, observe_exit,
};

enum StreamEvent {
    Chunk(usize, Vec<u8>),
    Eof,
    Failed,
}

fn forward<R: Read>(stream: &mut R, buffer: &mut [u8], identifier: usize, sender: &SyncSender<StreamEvent>) -> bool {
    match stream.read(buffer) {
        Ok(0) => {
            let _ = sender.send(StreamEvent::Eof);
            false
        }
        Ok(count) => sender
            .send(StreamEvent::Chunk(identifier, buffer[..count].to_vec()))
            .is_ok(),
        Err(_) => {
            let _ = sender.send(StreamEvent::Failed);
            false
        }
    }
}

fn read_stream<R: Read + Send + 'static>(
    mut stream: R,
    identifier: usize,
    sender: SyncSender<StreamEvent>,
) -> JoinHandle<()> {
    thread::spawn(move || {
        let mut buffer = [0u8; READ_CHUNK_IN_BYTES];
        while forward(&mut stream, &mut buffer, identifier, &sender) {}
    })
}

fn returncode(status: ExitStatus) -> i32 {
    use std::os::unix::process::ExitStatusExt;
    status
        .code()
        .or_else(|| status.signal().map(|signal| -signal))
        .unwrap_or(-1)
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

#[derive(Default)]
struct Collection {
    buffers: [Vec<u8>; 2],
    open_streams: usize,
    problem: Option<String>,
}

fn take_streams(child: &mut Child) -> Option<(ChildStdout, ChildStderr)> {
    Some((child.stdout.take()?, child.stderr.take()?))
}

fn receive(
    receiver: &Receiver<StreamEvent>,
    remaining: Duration,
    collection: &mut Collection,
    output_limit: usize,
) -> Option<&'static str> {
    match receiver.recv_timeout(remaining) {
        Ok(StreamEvent::Chunk(identifier, chunk)) => {
            let used = collection.buffers[0].len() + collection.buffers[1].len();
            match chunk.len() > output_limit.saturating_sub(used) {
                true => Some("native tool exceeded the output limit"),
                false => {
                    collection.buffers[identifier].extend_from_slice(&chunk);
                    None
                }
            }
        }
        Ok(StreamEvent::Eof) => {
            collection.open_streams -= 1;
            None
        }
        Ok(StreamEvent::Failed) | Err(RecvTimeoutError::Disconnected) => Some("native tool output could not be read"),
        Err(RecvTimeoutError::Timeout) => Some("native tool timed out"),
    }
}

fn collect(receiver: &Receiver<StreamEvent>, deadline: Instant, output_limit: usize) -> Collection {
    let mut collection = Collection {
        open_streams: 2,
        ..Collection::default()
    };
    while collection.open_streams > 0 && collection.problem.is_none() {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            collection.problem = Some("native tool timed out".to_string());
            break;
        }
        collection.problem = receive(receiver, remaining, &mut collection, output_limit).map(str::to_string);
    }
    collection
}

fn reap(child: &mut Child, problem: &mut Option<String>) -> Option<ExitStatus> {
    let deadline = Instant::now() + Duration::from_secs_f64(PROCESS_REAP_TIMEOUT_IN_SECONDS);
    match wait_until(child, deadline) {
        Ok(Some(status)) => Some(status),
        Ok(None) | Err(_) => {
            if problem.is_none() {
                *problem = Some("native tool process could not be reaped".to_string());
            }
            None
        }
    }
}

fn stop_and_reap(child: &mut Child, pid: u32, problem: &mut Option<String>) -> Option<ExitStatus> {
    let signal_result = kill_group(pid);
    let status = reap(child, problem);
    let failed = match signal_result {
        Ok(()) | Err(GroupSignalError::Absent) => false,
        Err(GroupSignalError::Denied) => !group_absent(pid),
        Err(GroupSignalError::Failed) => true,
    };
    if failed && problem.is_none() {
        *problem = Some("native tool process could not be reaped".to_string());
    }
    status
}

fn join_readers(threads: (JoinHandle<()>, JoinHandle<()>), open_streams: usize) {
    if open_streams > 0 {
        return;
    }
    let (first, second) = threads;
    let _ = first.join();
    let _ = second.join();
}

fn finish(
    child: &mut Child,
    pid: u32,
    deadline: Instant,
    receiver: Receiver<StreamEvent>,
    threads: (JoinHandle<()>, JoinHandle<()>),
    mut collection: Collection,
) -> ProcessResult {
    let mut problem = collection.problem.take();
    if problem.is_none()
        && let Err(message) = observe_exit(pid, deadline)
    {
        problem = Some(message.to_string());
    }
    let status = stop_and_reap(child, pid, &mut problem);
    drop(receiver);
    join_readers(threads, collection.open_streams);
    let [stdout, stderr] = collection.buffers;
    ProcessResult::new(stdout, stderr, status.map(returncode), problem)
}

pub(super) fn capture(mut child: Child, timeout: Duration, output_limit: usize) -> ProcessResult {
    let pid = child.id();
    let deadline = Instant::now() + timeout;
    let Some((stdout, stderr)) = take_streams(&mut child) else {
        let _ = kill_group(pid);
        let _ = wait_until(
            &mut child,
            Instant::now() + Duration::from_secs_f64(PROCESS_REAP_TIMEOUT_IN_SECONDS),
        );
        return failure("native tool output could not be read");
    };
    let (sender, receiver) = mpsc::sync_channel(16);
    let threads = (read_stream(stdout, 0, sender.clone()), read_stream(stderr, 1, sender));
    let collection = collect(&receiver, deadline, output_limit);
    finish(&mut child, pid, deadline, receiver, threads, collection)
}
