use std::io::{self, BufRead, BufReader, Write};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

use crate::reports::outcomes::Outcome;

pub(super) use super::codec::Reply;
pub use super::codec::worker_main;
use super::codec::{Protocol, encode_binary_request, read_reply};
#[cfg(test)]
use super::codec::{WORKER_BIN_ENV, encode_json_request};

pub(super) type Fresh = (String, Outcome, Option<[u8; 32]>);

const DEADLINE: Duration = Duration::from_secs(70);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(1);
pub(super) const UNSTARTABLE_WORKER_REASON: &str = "the worker could not start";
pub(super) const LOST_FILE_REASON: &str = "the parser crashed or timed out on this file";

pub(super) struct Worker {
    pub(super) child: Child,
    input: Option<Sender<Vec<u8>>>,
    replies: Receiver<Reply>,
    reader: Option<thread::JoinHandle<()>>,
    #[cfg(test)]
    protocol: Protocol,
    configured: Option<(Vec<String>, bool)>,
    healthy: bool,
}

pub(super) fn wait_for_exit(child: &mut Child, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    let mut spins = 0u8;
    let mut pause = Duration::from_micros(250);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return true,
            Ok(None) => {}
            Err(_) => return false,
        }
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            return false;
        };
        if spins < 32 {
            spins += 1;
            thread::yield_now();
            continue;
        }
        thread::sleep(pause.min(remaining));
        pause = (pause * 2).min(Duration::from_millis(10));
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.input.take();
        if self.healthy && self.shutdown_cleanly() {
            return;
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        self.join_reader();
    }
}

fn exchange(
    protocol: Protocol,
    mut stdin: impl Write,
    mut output: impl BufRead,
    requests: Receiver<Vec<u8>>,
    sender: Sender<Reply>,
) {
    let mut buf = Vec::new();
    for request in requests {
        if stdin.write_all(&request).is_err() {
            break;
        }
        let Some(reply) = read_reply(protocol, &mut output, &mut buf) else {
            break;
        };
        if sender.send(reply).is_err() {
            break;
        }
    }
}

fn spawn_exchange(
    child: &mut Child,
    protocol: Protocol,
    requests: Receiver<Vec<u8>>,
    sender: Sender<Reply>,
) -> io::Result<thread::JoinHandle<()>> {
    let stdin = child
        .stdin
        .take()
        .ok_or_else(|| io::Error::other("missing worker stdin"))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("missing worker stdout"))?;
    let output = BufReader::new(stdout);
    thread::Builder::new().spawn(move || exchange(protocol, stdin, output, requests, sender))
}

impl Worker {
    fn start_with(command: &mut Command, protocol: Protocol) -> io::Result<Self> {
        let child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let (input, requests) = mpsc::channel::<Vec<u8>>();
        let (sender, replies) = mpsc::channel();
        let mut worker = Self {
            child,
            input: Some(input),
            replies,
            reader: None,
            #[cfg(test)]
            protocol,
            configured: None,
            healthy: false,
        };
        worker.reader = Some(spawn_exchange(&mut worker.child, protocol, requests, sender)?);
        worker.healthy = true;
        Ok(worker)
    }

    #[cfg(test)]
    pub(super) fn start(command: &mut Command) -> io::Result<Self> {
        command.env_remove(WORKER_BIN_ENV);
        Self::start_with(command, Protocol::JsonLines)
    }

    pub(super) fn start_binary(command: &mut Command) -> io::Result<Self> {
        Self::start_with(command, Protocol::Binary)
    }

    fn encode_request(&mut self, path: &str, only: &[String], edges: bool) -> io::Result<Vec<u8>> {
        #[cfg(test)]
        if matches!(self.protocol, Protocol::JsonLines) {
            return encode_json_request(path, only, edges);
        }
        let unchanged = self
            .configured
            .as_ref()
            .is_some_and(|(saved_only, saved_edges)| saved_only.as_slice() == only && *saved_edges == edges);
        if unchanged {
            return encode_binary_request(path, None);
        }
        self.configured = Some((only.to_vec(), edges));
        encode_binary_request(path, Some((only, edges)))
    }

    pub(super) fn request(&mut self, path: &str, only: &[String], edges: bool, timeout: Duration) -> io::Result<Reply> {
        let request = self.encode_request(path, only, edges)?;
        self.healthy = false;
        self.input
            .as_ref()
            .ok_or_else(|| io::Error::other("worker closed"))?
            .send(request)
            .map_err(io::Error::other)?;
        let reply = self.replies.recv_timeout(timeout).map_err(io::Error::other)?;
        self.healthy = true;
        Ok(reply)
    }

    fn join_reader(&mut self) {
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }

    fn shutdown_cleanly(&mut self) -> bool {
        self.join_reader();
        wait_for_exit(&mut self.child, SHUTDOWN_TIMEOUT)
    }
}

pub(super) fn inspect(worker: &mut Option<Worker>, path: &str, only: &[String], edges: bool) -> Reply {
    let Some(active) = worker else {
        return (Outcome::Unchecked(UNSTARTABLE_WORKER_REASON.into()), None);
    };
    match active.request(path, only, edges, DEADLINE) {
        Ok(reply) => reply,
        Err(_) => {
            *worker = None;
            (Outcome::Unchecked(LOST_FILE_REASON.into()), None)
        }
    }
}
