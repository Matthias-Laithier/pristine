use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

use super::FIXTURE_URL;
use crate::services::native_tools::downloader::{
    ARTIFACT_LIMIT_IN_BYTES, DOWNLOAD_FAILURE, HEADER_LIMIT, READ_CHUNK_IN_BYTES, SIZE_LIMIT,
};
use crate::services::native_tools::processes::{ProcessResult, ProcessRunner};
use crate::services::native_tools::transport::{command, get_with_runner, parse_response};

type RecordedCall = (Vec<String>, f64, usize);

struct FakeRunner(ProcessResult, Mutex<Vec<RecordedCall>>);

impl FakeRunner {
    fn new(result: ProcessResult) -> Self {
        Self(result, Mutex::new(Vec::new()))
    }

    fn calls(&self) -> Vec<RecordedCall> {
        self.1.lock().unwrap().drain(..).collect()
    }
}

impl ProcessRunner for FakeRunner {
    fn run(&self, command: &[String], _cwd: &Path, timeout: f64, output_limit: usize) -> ProcessResult {
        self.1.lock().unwrap().push((command.to_vec(), timeout, output_limit));
        self.0.clone()
    }
}

fn ok_process(stdout: &[u8]) -> ProcessResult {
    ProcessResult::new(stdout.to_vec(), Vec::new(), Some(0), None)
}

fn process(stdout: &[u8], code: Option<i32>, problem: Option<&str>) -> ProcessResult {
    ProcessResult::new(stdout.to_vec(), Vec::new(), code, problem.map(str::to_string))
}

fn run_error(result: ProcessResult) -> String {
    let runner = FakeRunner::new(result);
    get_with_runner(&runner, FIXTURE_URL, Duration::from_secs(5), Duration::from_secs(1))
        .unwrap_err()
        .0
}

#[test]
fn curl_command_uses_structured_arguments_and_preserves_url_verbatim() {
    let url = "https://github.com/org/repo/releases/download/v1.0/my file [1]{a,b} --weird";
    let max_filesize = (ARTIFACT_LIMIT_IN_BYTES + 1).to_string();
    let expected = [
        "curl",
        "-q",
        "--globoff",
        "--fail",
        "--silent",
        "--show-error",
        "--include",
        "--suppress-connect-headers",
        "--max-time",
        "2.500",
        "--connect-timeout",
        "0.750",
        "--max-filesize",
        &max_filesize,
        "--request",
        "GET",
        "--",
        url,
    ];
    assert_eq!(
        command(url, Duration::from_millis(2500), Duration::from_millis(750)),
        expected
    );
}

#[test]
fn curl_command_clamps_sub_millisecond_timeouts_nonzero() {
    let args = command(FIXTURE_URL, Duration::from_micros(100), Duration::from_nanos(1));
    assert_eq!(args[9], "0.001");
    assert_eq!(args[11], "0.001");
}

#[test]
fn parse_response_skips_proxy_connect_and_interim_headers() {
    let proxy = concat!(
        "HTTP/1.1 200 Connection established\r\n\r\n",
        "HTTP/2 200 \r\ncontent-type: application/octet-stream\r\n\r\n",
        "abc"
    );
    let response = parse_response(proxy.as_bytes()).unwrap();
    assert_eq!(
        (response.status, response.location, response.body),
        (200, None, b"abc".to_vec())
    );

    let proxy_interim = concat!(
        "HTTP/1.0 200 Connection Established\r\nProxy-Agent: Squid/5.7\r\n\r\n",
        "HTTP/1.1 103 Early Hints\r\nLink: </preload>; rel=preload\r\n\r\n",
        "HTTP/1.1 100 Continue\r\n\r\n",
        "HTTP/1.1 302 Found\r\nLocation: https://release-assets.githubusercontent.com/pinned\r\n\r\n"
    );
    let redirect = parse_response(proxy_interim.as_bytes()).unwrap();
    assert_eq!(redirect.status, 302);
    assert_eq!(
        redirect.location.as_deref(),
        Some("https://release-assets.githubusercontent.com/pinned")
    );
    assert!(redirect.body.is_empty());
}

#[test]
fn parse_response_preserves_http_like_bodies_and_earliest_terminator() {
    let body = b"HTTP/1.1 200 OK\r\n\r\ninner";
    let mut payload = b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\n\r\n".to_vec();
    payload.extend_from_slice(body);
    assert_eq!(parse_response(&payload).unwrap().body, body);

    let headerless = b"HTTP/2 200\r\n\r\nHTTP/2 200\r\ncontent-length: 3\r\n\r\nabc";
    assert_eq!(
        parse_response(headerless).unwrap().body,
        b"HTTP/2 200\r\ncontent-length: 3\r\n\r\nabc"
    );

    let lf_headers = b"HTTP/1.1 200 OK\nContent-Length: 10\n\nabc\r\n\r\ndef";
    assert_eq!(parse_response(lf_headers).unwrap().body, b"abc\r\n\r\ndef");

    let mut binary = b"HTTP/2 200\r\n\r\n".to_vec();
    binary.extend_from_slice(&[0xff, 0x00, 0xfe]);
    assert_eq!(parse_response(&binary).unwrap().body, [0xff, 0x00, 0xfe]);
}

#[test]
fn parse_response_rejects_incomplete_proxy_interim_malformed_or_oversized_headers() {
    assert!(parse_response(b"HTTP/1.1 200 Connection established\r\n\r\n").is_none());
    assert!(parse_response(b"HTTP/1.1 100 Continue\r\n\r\n").is_none());
    assert!(parse_response(b"GARBAGE 200 OK\r\n\r\nbody").is_none());
    assert!(parse_response(b"HTTP/1.1 20 OK\r\n\r\nbody").is_none());

    let oversized = format!(
        "HTTP/1.1 200 Connection established\r\n\r\nHTTP/1.1 200 OK\r\nX-Pad: {}\r\n\r\nabc",
        "a".repeat(HEADER_LIMIT)
    );
    assert!(parse_response(oversized.as_bytes()).is_none());
}

#[test]
fn runner_passes_structured_command_and_bounds() {
    let payload = b"HTTP/1.1 200 Connection established\r\n\r\nHTTP/2 200\r\n\r\nabc";
    let runner = FakeRunner::new(ok_process(payload));
    let response = get_with_runner(&runner, FIXTURE_URL, Duration::from_secs(5), Duration::from_secs(1)).unwrap();
    assert_eq!((response.status, response.body), (200, b"abc".to_vec()));
    let calls = runner.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].1, 5.0);
    assert_eq!(calls[0].2, ARTIFACT_LIMIT_IN_BYTES + HEADER_LIMIT + READ_CHUNK_IN_BYTES);
    assert_eq!(calls[0].0.last().map(String::as_str), Some(FIXTURE_URL));
}

#[test]
fn runner_maps_timeouts_size_limits_and_exit_failures() {
    let payload = b"HTTP/1.1 200 Connection established\r\n\r\nHTTP/2 200\r\n\r\nabc";
    for (result, expected) in [
        (
            process(b"", Some(-9), Some("native tool timed out")),
            "native tool timed out",
        ),
        (process(b"", Some(28), None), "native tool timed out"),
        (
            process(b"", None, Some("native tool could not start")),
            "native tool could not start",
        ),
        (
            process(payload, Some(0), Some("native tool process could not be reaped")),
            "native tool process could not be reaped",
        ),
        (process(b"", Some(63), None), SIZE_LIMIT),
        (
            process(b"", None, Some("native tool exceeded the output limit")),
            SIZE_LIMIT,
        ),
        (process(payload, Some(22), None), DOWNLOAD_FAILURE),
    ] {
        assert_eq!(run_error(result), expected);
    }
    let mut oversized = b"HTTP/2 200\r\n\r\n".to_vec();
    oversized.resize(oversized.len() + ARTIFACT_LIMIT_IN_BYTES + 1, b'x');
    assert_eq!(run_error(ok_process(&oversized)), SIZE_LIMIT);
}
