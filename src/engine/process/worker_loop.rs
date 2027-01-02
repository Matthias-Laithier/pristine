use std::borrow::Cow;
use std::io::{self, BufRead, Read, Write};

use super::super::inspect::inspect_file_impl;
use super::codec::{BinaryRequest, Reply, WORKER_BIN_ENV, read_binary_frame, write_binary_frame};

const STDIN_BUF_CAPACITY: usize = 64 * 1024;
const STDOUT_BUF_CAPACITY: usize = 256 * 1024;
const REQ_BUF_CAPACITY: usize = 4096;
const REP_BUF_CAPACITY: usize = 64 * 1024;

fn answer(request: &BinaryRequest<'_>, output: &mut impl Write, rep_buf: &mut Vec<u8>) -> io::Result<()> {
    match request {
        BinaryRequest::Single(path) => write_binary_frame(output, &inspect_file_impl(path), rep_buf),
        BinaryRequest::Batch(paths) => {
            let replies: Vec<Reply> = paths.iter().map(|path| inspect_file_impl(path)).collect();
            write_binary_frame(output, &replies, rep_buf)
        }
    }
}

pub(super) fn run_json_loop(stdin: &mut impl BufRead, output: &mut impl Write) -> io::Result<()> {
    let mut line = String::new();
    while {
        line.clear();
        stdin.read_line(&mut line)? > 0
    } {
        let path: Cow<'_, str> = serde_json::from_str(&line)?;
        let reply = inspect_file_impl(&path);
        serde_json::to_writer(&mut *output, &reply)?;
        output.write_all(b"\n")?;
        output.flush()?;
    }
    Ok(())
}

pub(super) fn run_binary_loop(stdin: &mut impl Read, output: &mut impl Write) -> io::Result<()> {
    let mut reader = io::BufReader::with_capacity(STDIN_BUF_CAPACITY, stdin);
    let (mut req_buf, mut rep_buf) = (
        Vec::with_capacity(REQ_BUF_CAPACITY),
        Vec::with_capacity(REP_BUF_CAPACITY),
    );
    while let Some(request) = read_binary_frame::<BinaryRequest<'_>>(&mut reader, &mut req_buf)? {
        answer(&request, output, &mut rep_buf)?;
        output.flush()?;
    }
    Ok(())
}

pub fn worker_main() -> io::Result<()> {
    let mut stdin = io::stdin().lock();
    let mut output = io::BufWriter::with_capacity(STDOUT_BUF_CAPACITY, io::stdout().lock());
    if std::env::var_os(WORKER_BIN_ENV).is_some_and(|value| value == "1") {
        return run_binary_loop(&mut stdin, &mut output);
    }
    run_json_loop(&mut stdin, &mut output)
}
