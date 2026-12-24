use std::borrow::Cow;
use std::io::{self, BufRead, Read, Write};

use bincode::Options;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::reports::outcomes::Outcome;

use super::super::inspect::inspect_file_impl;
use super::super::plan::{FactNeeds, FilePlan};

pub(super) type Reply = (Outcome, Option<[u8; 32]>);
pub(super) const MAX_REPLY: u64 = 64 * 1024 * 1024;
pub(super) const WORKER_BIN_ENV: &str = "PRISTINE_WORKER_BIN";

#[derive(Clone, Copy)]
pub(super) enum Protocol {
    #[cfg(test)]
    JsonLines,
    Binary,
}

#[derive(Serialize, Deserialize)]
pub(super) enum BinaryRequest<'a> {
    Single(Cow<'a, str>, Option<(Cow<'a, [String]>, bool)>),
    Batch(Cow<'a, [String]>, Option<(Cow<'a, [String]>, bool)>),
}

fn binary_options() -> impl Options {
    bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .with_limit(MAX_REPLY)
}

fn checked_frame_len(length: usize) -> io::Result<u32> {
    if (length as u64) > MAX_REPLY {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "frame exceeds limit"));
    }
    u32::try_from(length).map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "frame exceeds u32"))
}

#[cfg(test)]
pub(super) fn encode_json_request(path: &str, only: &[String], edges: bool) -> io::Result<Vec<u8>> {
    let mut request = serde_json::to_vec(&(path, only, edges))?;
    request.push(b'\n');
    Ok(request)
}

fn encode_binary_frame<T: Serialize>(frame: &mut Vec<u8>, value: &T) -> io::Result<()> {
    frame.clear();
    frame.extend_from_slice(&[0u8; 4]);
    binary_options()
        .serialize_into(&mut *frame, value)
        .map_err(io::Error::other)?;
    let length = checked_frame_len(frame.len() - 4)?;
    frame[..4].copy_from_slice(&length.to_le_bytes());
    Ok(())
}

fn encode_payload(payload: &BinaryRequest<'_>, cap: usize) -> io::Result<Vec<u8>> {
    let mut frame = Vec::with_capacity(cap);
    encode_binary_frame(&mut frame, payload)?;
    Ok(frame)
}

pub(super) fn encode_binary_request(path: &str, config: Option<(&[String], bool)>) -> io::Result<Vec<u8>> {
    let config = config.map(|(only, edges)| (Cow::Borrowed(only), edges));
    encode_payload(&BinaryRequest::Single(Cow::Borrowed(path), config), 64 + path.len())
}

pub(super) fn encode_binary_batch_request(paths: &[String], config: Option<(&[String], bool)>) -> io::Result<Vec<u8>> {
    let config = config.map(|(only, edges)| (Cow::Borrowed(only), edges));
    let cap = 64 + paths.iter().map(|p| 8 + p.len()).sum::<usize>();
    encode_payload(&BinaryRequest::Batch(Cow::Borrowed(paths), config), cap)
}

pub(super) fn write_binary_frame<T: Serialize>(w: &mut impl Write, v: &T, buf: &mut Vec<u8>) -> io::Result<()> {
    encode_binary_frame(buf, v)?;
    w.write_all(buf)
}

fn read_header(reader: &mut impl Read) -> io::Result<Option<usize>> {
    let mut header = [0u8; 4];
    let mut filled = 0;
    while filled < header.len() {
        match reader.read(&mut header[filled..]) {
            Ok(0) if filled == 0 => return Ok(None),
            Ok(0) => return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "truncated frame header")),
            Ok(count) => filled += count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        }
    }
    let length = u32::from_le_bytes(header) as usize;
    checked_frame_len(length)?;
    Ok(Some(length))
}

pub(super) fn read_binary_frame<T: DeserializeOwned>(
    reader: &mut impl Read,
    buf: &mut Vec<u8>,
) -> io::Result<Option<T>> {
    let Some(length) = read_header(reader)? else {
        return Ok(None);
    };
    buf.resize(length, 0);
    reader.read_exact(buf)?;
    binary_options().deserialize(buf).map(Some).map_err(io::Error::other)
}

#[cfg(test)]
fn read_json_reply(reader: &mut impl BufRead, line: &mut Vec<u8>) -> Option<Reply> {
    line.clear();
    reader.take(MAX_REPLY).read_until(b'\n', line).ok()?;
    (line.last() == Some(&b'\n')).then(|| serde_json::from_slice(line).ok())?
}

#[cfg(test)]
pub(super) fn read_reply(protocol: Protocol, reader: &mut impl BufRead, buf: &mut Vec<u8>) -> Option<Reply> {
    read_replies(protocol, false, reader, buf)?.into_iter().next()
}

pub(super) fn read_replies(
    protocol: Protocol,
    is_batch: bool,
    reader: &mut impl BufRead,
    buf: &mut Vec<u8>,
) -> Option<Vec<Reply>> {
    match (protocol, is_batch) {
        #[cfg(test)]
        (Protocol::JsonLines, _) => read_json_reply(reader, buf).map(|r| vec![r]),
        (Protocol::Binary, false) => read_binary_frame(reader, buf).ok().flatten().map(|r| vec![r]),
        (Protocol::Binary, true) => read_binary_frame(reader, buf).ok().flatten(),
    }
}

pub(super) fn run_json_loop(stdin: &mut impl BufRead, output: &mut impl Write) -> io::Result<()> {
    let mut plan = FilePlan::default();
    let mut line = String::new();
    while {
        line.clear();
        stdin.read_line(&mut line)? > 0
    } {
        let (path, only, edges): (Cow<'_, str>, Vec<String>, bool) = serde_json::from_str(&line)?;
        let needs = plan.select(only, edges);
        let reply = inspect_file_impl(&path, &mut plan, needs);
        serde_json::to_writer(&mut *output, &reply)?;
        output.write_all(b"\n")?;
        output.flush()?;
    }
    Ok(())
}

fn handle_binary_request(
    request: BinaryRequest<'_>,
    state: (&mut FilePlan, &mut FactNeeds),
    output: &mut impl Write,
    rep_buf: &mut Vec<u8>,
) -> io::Result<()> {
    let (plan, needs) = state;
    let config = match &request {
        BinaryRequest::Single(_, config) | BinaryRequest::Batch(_, config) => config.as_ref(),
    };
    if let Some((only, edges)) = config {
        *needs = plan.select(only.to_vec(), *edges);
    }
    match request {
        BinaryRequest::Single(path, _) => write_binary_frame(output, &inspect_file_impl(&path, plan, *needs), rep_buf),
        BinaryRequest::Batch(paths, _) => {
            let replies: Vec<Reply> = paths.iter().map(|p| inspect_file_impl(p, plan, *needs)).collect();
            write_binary_frame(output, &replies, rep_buf)
        }
    }
}

pub(super) fn run_binary_loop(stdin: &mut impl Read, output: &mut impl Write) -> io::Result<()> {
    let mut plan = FilePlan::default();
    let mut needs = plan.select(Vec::new(), false);
    let (mut req_buf, mut rep_buf) = (Vec::with_capacity(256), Vec::with_capacity(256));
    while let Some(request) = read_binary_frame::<BinaryRequest<'_>>(stdin, &mut req_buf)? {
        handle_binary_request(request, (&mut plan, &mut needs), output, &mut rep_buf)?;
        output.flush()?;
    }
    Ok(())
}

pub fn worker_main() -> io::Result<()> {
    let mut stdin = io::stdin().lock();
    let mut output = io::BufWriter::new(io::stdout().lock());
    if std::env::var_os(WORKER_BIN_ENV).is_some_and(|value| value == "1") {
        return run_binary_loop(&mut stdin, &mut output);
    }
    run_json_loop(&mut stdin, &mut output)
}

#[cfg(test)]
#[path = "codec_tests.rs"]
mod tests;
