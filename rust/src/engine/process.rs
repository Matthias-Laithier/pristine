use std::io::{self, BufRead, BufReader, Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::Duration;

use crate::reports::outcomes::Outcome;

use super::inspect::inspect_file_impl;
use super::plan::FactNeeds;

type Reply = (Outcome, Option<[u8; 32]>);
type Fresh = (String, Outcome, Option<[u8; 32]>);
const MAX_REPLY: u64 = 64 * 1024 * 1024;
const DEADLINE: Duration = Duration::from_secs(70);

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

struct Worker {
    child: Child,
    input: Option<Sender<Vec<u8>>>,
    replies: Receiver<Reply>,
    reader: Option<thread::JoinHandle<()>>,
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.input.take();
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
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

impl Worker {
    fn start(command: &mut Command) -> io::Result<Self> {
        let child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn()?;
        let (input, requests) = mpsc::channel::<Vec<u8>>();
        let (sender, replies) = mpsc::channel();
        let mut worker = Self {
            child,
            input: Some(input),
            replies,
            reader: None,
        };
        let stdin = worker
            .child
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("missing worker stdin"))?;
        let output = BufReader::new(
            worker
                .child
                .stdout
                .take()
                .ok_or_else(|| io::Error::other("missing worker stdout"))?,
        );
        worker.reader = Some(thread::Builder::new().spawn(move || exchange(stdin, output, requests, sender))?);
        Ok(worker)
    }

    fn request(&mut self, path: &str, only: &[String], edges: bool, timeout: Duration) -> io::Result<Reply> {
        let mut request = serde_json::to_vec(&(path, only, edges))?;
        request.push(b'\n');
        self.input
            .as_ref()
            .ok_or_else(|| io::Error::other("worker closed"))?
            .send(request)
            .map_err(io::Error::other)?;
        self.replies.recv_timeout(timeout).map_err(io::Error::other)
    }
}

fn inspect(worker: &mut Option<Worker>, path: &str, only: &[String], edges: bool) -> Reply {
    if worker.is_none() {
        *worker = std::env::current_exe()
            .and_then(|exe| Worker::start(Command::new(exe).arg("--inspect-worker")))
            .ok();
    }
    let Some(active) = worker else {
        return (Outcome::Unchecked("could not start inspection worker".into()), None);
    };
    match active.request(path, only, edges, DEADLINE) {
        Ok(reply) => reply,
        Err(_) => {
            *worker = None;
            (
                Outcome::Unchecked("the parser crashed or timed out on this file".into()),
                None,
            )
        }
    }
}

fn inspect_queue(paths: &[String], next: &AtomicUsize, only: &[String], edges: bool, sender: &Sender<Fresh>) {
    let mut worker = None;
    while let Some(path) = paths.get(next.fetch_add(1, Ordering::Relaxed)) {
        let (outcome, digest) = inspect(&mut worker, path, only, edges);
        if sender.send((path.clone(), outcome, digest)).is_err() {
            break;
        }
    }
}

pub(super) fn inspect_files(paths: &[String], jobs: usize, only: &[String], edges: bool) -> Vec<Fresh> {
    let next = AtomicUsize::new(0);
    let (sender, receiver) = mpsc::channel();
    let count = jobs.min(paths.len());
    let consume = || inspect_queue(paths, &next, only, edges, &sender);
    thread::scope(|scope| run_consumers(scope, count, consume));
    drop(sender);
    receiver.into_iter().collect()
}

fn run_consumers<'a>(scope: &'a thread::Scope<'a, '_>, count: usize, consume: impl Fn() + Copy + Send + 'a) {
    for _ in 1..count {
        if thread::Builder::new().spawn_scoped(scope, consume).is_err() {
            break;
        }
    }
    consume();
}

#[cfg(all(test, unix))]
mod tests;
