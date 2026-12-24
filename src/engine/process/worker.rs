use std::io::{self, BufRead, BufReader, Write};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

use crate::reports::outcomes::Outcome;

pub(super) use super::codec::Reply;
use super::codec::{Protocol, encode_binary_batch_request, encode_binary_request, read_replies};
#[cfg(test)]
use super::codec::{WORKER_BIN_ENV, encode_json_request};

pub(super) type Fresh = (String, Outcome, Option<[u8; 32]>);
type WireRequest = (Vec<u8>, bool);

const DEADLINE: Duration = Duration::from_secs(70);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(1);
pub(super) const UNSTARTABLE_WORKER_REASON: &str = "the worker could not start";
pub(super) const LOST_FILE_REASON: &str = "the parser crashed or timed out on this file";

pub(super) struct Worker {
    pub(super) child: Child,
    input: Option<Sender<WireRequest>>,
    replies: Receiver<Vec<Reply>>,
    reader: Option<thread::JoinHandle<()>>,
    #[cfg(test)]
    protocol: Protocol,
    configured: Option<(Vec<String>, bool)>,
    healthy: bool,
}

pub(super) fn wait_for_exit(child: &mut Child, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    let (mut spins, mut pause) = (0u8, Duration::from_micros(250));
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
        if self.healthy
            && self.reader.take().is_none_or(|r| r.join().is_ok())
            && wait_for_exit(&mut self.child, SHUTDOWN_TIMEOUT)
        {
            return;
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

fn exchange(
    protocol: Protocol,
    mut stdin: impl Write,
    mut output: impl BufRead,
    requests: Receiver<WireRequest>,
    sender: Sender<Vec<Reply>>,
) {
    let mut buf = Vec::new();
    for (frame, is_batch) in requests {
        if stdin.write_all(&frame).is_err() {
            break;
        }
        let Some(replies) = read_replies(protocol, is_batch, &mut output, &mut buf) else {
            break;
        };
        if sender.send(replies).is_err() {
            break;
        }
    }
}

impl Worker {
    fn start_with(command: &mut Command, protocol: Protocol) -> io::Result<Self> {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let stdin = child.stdin.take().ok_or_else(|| io::Error::other("missing stdin"))?;
        let stdout = child.stdout.take().ok_or_else(|| io::Error::other("missing stdout"))?;
        let (input, requests) = mpsc::channel::<WireRequest>();
        let (sender, replies) = mpsc::channel();
        let output = BufReader::new(stdout);
        let reader = thread::Builder::new().spawn(move || exchange(protocol, stdin, output, requests, sender))?;
        Ok(Self {
            child,
            input: Some(input),
            replies,
            reader: Some(reader),
            #[cfg(test)]
            protocol,
            configured: None,
            healthy: true,
        })
    }

    #[cfg(test)]
    pub(super) fn start(command: &mut Command) -> io::Result<Self> {
        command.env_remove(WORKER_BIN_ENV);
        Self::start_with(command, Protocol::JsonLines)
    }

    pub(super) fn start_binary(command: &mut Command) -> io::Result<Self> {
        Self::start_with(command, Protocol::Binary)
    }

    pub(super) fn is_binary(&self) -> bool {
        #[cfg(test)]
        return matches!(self.protocol, Protocol::Binary);
        #[cfg(not(test))]
        true
    }

    fn encode_with_config(
        &mut self,
        only: &[String],
        edges: bool,
        encode: impl FnOnce(Option<(&[String], bool)>) -> io::Result<Vec<u8>>,
    ) -> io::Result<Vec<u8>> {
        let same = self.configured.as_ref().is_some_and(|(o, e)| o == only && *e == edges);
        let frame = encode((!same).then_some((only, edges)))?;
        if !same {
            self.configured = Some((only.to_vec(), edges));
        }
        Ok(frame)
    }

    fn send_frame(&mut self, frame: Vec<u8>, is_batch: bool, timeout: Duration) -> io::Result<Vec<Reply>> {
        self.healthy = false;
        let input = self.input.as_ref().ok_or_else(|| io::Error::other("worker closed"))?;
        input.send((frame, is_batch)).map_err(io::Error::other)?;
        let replies = self.replies.recv_timeout(timeout).map_err(io::Error::other)?;
        self.healthy = true;
        Ok(replies)
    }

    fn encode_single(&mut self, path: &str, only: &[String], edges: bool) -> io::Result<Vec<u8>> {
        #[cfg(test)]
        if !self.is_binary() {
            return encode_json_request(path, only, edges);
        }
        self.encode_with_config(only, edges, |cfg| encode_binary_request(path, cfg))
    }

    pub(super) fn request(&mut self, path: &str, only: &[String], edges: bool, timeout: Duration) -> io::Result<Reply> {
        let frame = self.encode_single(path, only, edges)?;
        let mut replies = self.send_frame(frame, false, timeout)?;
        replies.pop().ok_or_else(|| io::Error::other("no reply"))
    }
}

pub(super) fn inspect(worker: &mut Option<Worker>, path: &str, only: &[String], edges: bool) -> Reply {
    let Some(active) = worker else {
        return (Outcome::Unchecked(UNSTARTABLE_WORKER_REASON.into()), None);
    };
    active.request(path, only, edges, DEADLINE).unwrap_or_else(|_| {
        *worker = None;
        (Outcome::Unchecked(LOST_FILE_REASON.into()), None)
    })
}

pub(super) fn inspect_batch(
    worker: &mut Option<Worker>,
    paths: &[String],
    only: &[String],
    edges: bool,
) -> Option<Vec<Reply>> {
    let active = worker.as_mut()?;
    let frame = active
        .encode_with_config(only, edges, |cfg| encode_binary_batch_request(paths, cfg))
        .ok()?;
    match active.send_frame(frame, true, DEADLINE) {
        Ok(replies) if replies.len() == paths.len() => Some(replies),
        _ => {
            *worker = None;
            None
        }
    }
}
