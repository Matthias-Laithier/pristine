use std::io::{self, BufRead, BufReader, Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

use crate::reports::outcomes::Outcome;

use super::super::inspect::inspect_file_impl;
use super::super::plan::FactNeeds;

pub(super) type Reply = (Outcome, Option<[u8; 32]>);
pub(super) type Fresh = (String, Outcome, Option<[u8; 32]>);

const MAX_REPLY: u64 = 64 * 1024 * 1024;
const DEADLINE: Duration = Duration::from_secs(70);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(1);
pub(super) const UNSTARTABLE_WORKER_REASON: &str = "the worker could not start";
pub(super) const LOST_FILE_REASON: &str = "the parser crashed or timed out on this file";

pub fn worker_main() -> io::Result<()> {
    let mut output = io::stdout().lock();
    for line in io::stdin().lock().lines() {
        let (path, only, edges): (String, Vec<String>, bool) = serde_json::from_str(&line?)?;
        let needs = FactNeeds::for_selectors(&only, edges);
        let reply = inspect_file_impl(&path, &only, needs);
        serde_json::to_writer(&mut output, &reply)?;
        output.write_all(b"\n")?;
        output.flush()?;
    }
    Ok(())
}

pub(super) struct Worker {
    pub(super) child: Child,
    input: Option<Sender<Vec<u8>>>,
    replies: Receiver<Reply>,
    reader: Option<thread::JoinHandle<()>>,
    healthy: bool,
}

pub(super) fn wait_for_exit(child: &mut Child, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    let mut pause = Duration::from_millis(1);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return true,
            Ok(None) => {}
            Err(_) => return false,
        }
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            return false;
        };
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

fn read_reply(reader: &mut impl BufRead) -> Option<Reply> {
    let mut line = Vec::new();
    reader.take(MAX_REPLY).read_until(b'\n', &mut line).ok()?;
    if line.last() != Some(&b'\n') {
        return None;
    }
    serde_json::from_slice(&line).ok()
}

fn exchange(mut stdin: impl Write, mut output: impl BufRead, requests: Receiver<Vec<u8>>, sender: Sender<Reply>) {
    for request in requests {
        if stdin.write_all(&request).is_err() {
            break;
        }
        let Some(reply) = read_reply(&mut output) else {
            break;
        };
        if sender.send(reply).is_err() {
            break;
        }
    }
}

fn spawn_exchange(
    child: &mut Child,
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
    thread::Builder::new().spawn(move || exchange(stdin, output, requests, sender))
}

impl Worker {
    pub(super) fn start(command: &mut Command) -> io::Result<Self> {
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
            healthy: false,
        };
        worker.reader = Some(spawn_exchange(&mut worker.child, requests, sender)?);
        worker.healthy = true;
        Ok(worker)
    }

    pub(super) fn request(&mut self, path: &str, only: &[String], edges: bool, timeout: Duration) -> io::Result<Reply> {
        let mut request = serde_json::to_vec(&(path, only, edges))?;
        request.push(b'\n');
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
