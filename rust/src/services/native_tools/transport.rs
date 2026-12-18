use std::time::Duration;

use crate::services::native_tools::processes::{ProcessResult, ProcessRunner, SystemProcessRunner};

use super::downloader::{
    ARTIFACT_LIMIT_IN_BYTES, DOWNLOAD_FAILURE, HEADER_LIMIT, HttpResponse, HttpTransport, NativeToolUnavailable,
    READ_CHUNK_IN_BYTES, SIZE_LIMIT, unavailable,
};

struct ParsedHeader {
    status: u16,
    explicit_connect: bool,
    location: Option<String>,
}

fn find_header_end(slice: &[u8]) -> Option<usize> {
    let crlf = slice
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .map(|position| position + 4);
    let lf = slice
        .windows(2)
        .position(|window| window == b"\n\n")
        .map(|position| position + 2);
    match (crlf, lf) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

fn parse_status_line(line: &str) -> Option<(u16, &str)> {
    let line = line.trim_end_matches('\r');
    let (version, rest) = line.split_once([' ', '\t'])?;
    if !version.starts_with("HTTP/") || version.len() <= 5 {
        return None;
    }
    let rest = rest.trim_start_matches([' ', '\t']);
    let (code, reason) = rest
        .split_once([' ', '\t'])
        .map(|(code, reason)| (code, reason.trim()))
        .unwrap_or((rest, ""));
    if code.len() != 3 || !code.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    Some((code.parse().ok()?, reason))
}

fn is_connect_reason(reason: &str) -> bool {
    let lowered = reason.to_ascii_lowercase();
    lowered.contains("connection established") || lowered.contains("tunnel established")
}

fn parse_header_block(bytes: &[u8]) -> Option<ParsedHeader> {
    let header = std::str::from_utf8(bytes).ok()?;
    let mut lines = header.lines();
    let (status, reason) = parse_status_line(lines.next()?)?;
    let location = lines.find_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.trim()
            .eq_ignore_ascii_case("location")
            .then(|| value.trim().to_string())
    });
    Some(ParsedHeader {
        status,
        explicit_connect: (200..300).contains(&status) && is_connect_reason(reason),
        location,
    })
}

pub(super) fn parse_response(payload: &[u8]) -> Option<HttpResponse> {
    let mut offset = 0;
    let mut allow_connect = true;
    loop {
        let remaining_budget = HEADER_LIMIT.checked_sub(offset)?;
        let slice = &payload[offset..];
        let window = &slice[..slice.len().min(remaining_budget)];
        let end = find_header_end(window)?;
        let header = parse_header_block(&window[..end])?;
        offset += end;
        if (100..200).contains(&header.status) || (allow_connect && header.explicit_connect) {
            allow_connect = false;
            continue;
        }
        return Some(HttpResponse {
            status: header.status,
            location: header.location,
            body: payload[offset..].to_vec(),
        });
    }
}

fn curl_timeout(duration: Duration) -> String {
    format!("{:.3}", duration.as_secs_f64().max(0.001))
}

pub(super) fn command(url: &str, timeout: Duration, socket_timeout: Duration) -> Vec<String> {
    vec![
        "curl".to_string(),
        "-q".to_string(),
        "--globoff".to_string(),
        "--fail".to_string(),
        "--silent".to_string(),
        "--show-error".to_string(),
        "--include".to_string(),
        "--suppress-connect-headers".to_string(),
        "--max-time".to_string(),
        curl_timeout(timeout),
        "--connect-timeout".to_string(),
        curl_timeout(socket_timeout),
        "--max-filesize".to_string(),
        (ARTIFACT_LIMIT_IN_BYTES + 1).to_string(),
        "--request".to_string(),
        "GET".to_string(),
        "--".to_string(),
        url.to_string(),
    ]
}

fn response_from_process(result: &ProcessResult) -> Result<HttpResponse, NativeToolUnavailable> {
    if let Some(problem) = result.problem.as_deref() {
        return Err(match problem {
            "native tool exceeded the output limit" => unavailable(SIZE_LIMIT),
            _ => unavailable(problem),
        });
    }
    if result.returncode == Some(28) {
        return Err(unavailable("native tool timed out"));
    }
    if result.returncode == Some(63) {
        return Err(unavailable(SIZE_LIMIT));
    }
    let response = parse_response(&result.stdout).ok_or_else(|| unavailable(DOWNLOAD_FAILURE))?;
    if response.body.len() > ARTIFACT_LIMIT_IN_BYTES {
        return Err(unavailable(SIZE_LIMIT));
    }
    if result.returncode != Some(0) {
        return Err(unavailable(DOWNLOAD_FAILURE));
    }
    Ok(response)
}

pub(super) fn get_with_runner(
    runner: &dyn ProcessRunner,
    url: &str,
    timeout: Duration,
    socket_timeout: Duration,
) -> Result<HttpResponse, NativeToolUnavailable> {
    let result = runner.run(
        &command(url, timeout, socket_timeout),
        &std::env::temp_dir(),
        timeout.as_secs_f64(),
        ARTIFACT_LIMIT_IN_BYTES + HEADER_LIMIT + READ_CHUNK_IN_BYTES,
    );
    response_from_process(&result)
}

impl HttpTransport for super::downloader::CurlTransport {
    fn get(
        &self,
        url: &str,
        timeout: Duration,
        socket_timeout: Duration,
    ) -> Result<HttpResponse, NativeToolUnavailable> {
        get_with_runner(&SystemProcessRunner, url, timeout, socket_timeout)
    }
}
