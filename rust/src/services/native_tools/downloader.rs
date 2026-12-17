use std::fmt;
use std::time::{Duration, Instant};

use crate::services::native_tools::processes::run_process;

pub const ARTIFACT_LIMIT_IN_BYTES: usize = 64 * 1024 * 1024;
pub const READ_CHUNK_IN_BYTES: usize = 65_536;
pub const TRUSTED_ORIGINS: [&str; 2] = ["https://github.com/", "https://release-assets.githubusercontent.com/"];
pub const DOWNLOAD_FAILURE: &str = "native tool download failed; check HTTPS connectivity and retry";
pub const UNTRUSTED_URL: &str = "native tool release URL is not trusted";
pub const INVALID_RESPONSE: &str = "native tool release response is not HTTPS";
pub const SIZE_LIMIT: &str = "native tool release exceeded the download size limit";
pub const FAILURE_MESSAGES: [&str; 4] = [DOWNLOAD_FAILURE, UNTRUSTED_URL, INVALID_RESPONSE, SIZE_LIMIT];
const HEADER_LIMIT: usize = 64 * 1024;
const MAX_REDIRECTS: usize = 2;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeToolUnavailable(pub String);

impl fmt::Display for NativeToolUnavailable {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for NativeToolUnavailable {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpResponse {
    pub status: u16,
    pub location: Option<String>,
    pub body: Vec<u8>,
}

pub trait HttpTransport: Send + Sync {
    fn get(
        &self,
        url: &str,
        timeout: Duration,
        socket_timeout: Duration,
    ) -> Result<HttpResponse, NativeToolUnavailable>;
}

#[derive(Debug, Clone, Copy, Default)]
pub struct CurlTransport;

pub fn trusted_url(url: &str) -> Result<(), NativeToolUnavailable> {
    if TRUSTED_ORIGINS.iter().any(|origin| url.starts_with(origin)) {
        Ok(())
    } else {
        Err(NativeToolUnavailable(UNTRUSTED_URL.to_string()))
    }
}

fn header_end(payload: &[u8]) -> Option<usize> {
    payload
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .map(|position| position + 4)
        .or_else(|| {
            payload
                .windows(2)
                .position(|window| window == b"\n\n")
                .map(|position| position + 2)
        })
}

fn parse_response(payload: &[u8]) -> Option<HttpResponse> {
    let end = header_end(payload)?;
    if end > HEADER_LIMIT {
        return None;
    }
    let header = std::str::from_utf8(&payload[..end]).ok()?;
    let mut lines = header.lines();
    let status = lines.next()?.split_whitespace().nth(1)?.parse().ok()?;
    let location = lines.find_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.eq_ignore_ascii_case("location").then(|| value.trim().to_string())
    });
    Some(HttpResponse {
        status,
        location,
        body: payload[end..].to_vec(),
    })
}

impl HttpTransport for CurlTransport {
    fn get(
        &self,
        url: &str,
        timeout: Duration,
        socket_timeout: Duration,
    ) -> Result<HttpResponse, NativeToolUnavailable> {
        let maximum = (ARTIFACT_LIMIT_IN_BYTES + 1).to_string();
        let command = vec![
            "curl".to_string(),
            "--fail".to_string(),
            "--silent".to_string(),
            "--show-error".to_string(),
            "--include".to_string(),
            "--max-time".to_string(),
            format!("{:.3}", timeout.as_secs_f64()),
            "--connect-timeout".to_string(),
            format!("{:.3}", socket_timeout.as_secs_f64()),
            "--max-filesize".to_string(),
            maximum,
            "--request".to_string(),
            "GET".to_string(),
            url.to_string(),
        ];
        let result = run_process(
            &command,
            &std::env::temp_dir(),
            timeout.as_secs_f64(),
            ARTIFACT_LIMIT_IN_BYTES + HEADER_LIMIT + READ_CHUNK_IN_BYTES,
        );
        if result.problem.as_deref() == Some("native tool timed out") {
            return Err(NativeToolUnavailable("native tool timed out".to_string()));
        }
        if result.returncode == Some(63) || result.problem.as_deref() == Some("native tool exceeded the output limit") {
            return Err(NativeToolUnavailable(SIZE_LIMIT.to_string()));
        }
        let response =
            parse_response(&result.stdout).ok_or_else(|| NativeToolUnavailable(DOWNLOAD_FAILURE.to_string()))?;
        if response.body.len() > ARTIFACT_LIMIT_IN_BYTES {
            return Err(NativeToolUnavailable(SIZE_LIMIT.to_string()));
        }
        if result.problem.is_some() || result.returncode != Some(0) {
            return Err(NativeToolUnavailable(DOWNLOAD_FAILURE.to_string()));
        }
        Ok(response)
    }
}

fn authority(url: &str) -> Option<&str> {
    url.strip_prefix("https://")?
        .split('/')
        .next()
        .filter(|authority| !authority.is_empty())
}

fn redirect_url(current: &str, location: &str) -> String {
    if location.starts_with("https://") {
        return location.to_string();
    }
    if let Some(authority) = authority(current) {
        if location.starts_with("//") {
            return format!("https:{location}");
        }
        if location.starts_with('/') {
            return format!("https://{authority}{location}");
        }
        let base = current.rsplit_once('/').map(|(base, _)| base).unwrap_or(current);
        return format!("{base}/{location}");
    }
    location.to_string()
}

pub fn download_with_transport(
    url: &str,
    socket_timeout: Duration,
    deadline: Duration,
    transport: &dyn HttpTransport,
) -> Result<Vec<u8>, NativeToolUnavailable> {
    if socket_timeout.is_zero() || deadline.is_zero() {
        return Err(NativeToolUnavailable(DOWNLOAD_FAILURE.to_string()));
    }
    let started = Instant::now();
    let mut current = url.to_string();
    let mut redirects = 0;
    loop {
        trusted_url(&current)?;
        let remaining = deadline.saturating_sub(started.elapsed());
        if remaining.is_zero() {
            return Err(NativeToolUnavailable("native tool timed out".to_string()));
        }
        let response = transport.get(&current, remaining, socket_timeout.min(remaining))?;
        if response.body.len() > ARTIFACT_LIMIT_IN_BYTES {
            return Err(NativeToolUnavailable(SIZE_LIMIT.to_string()));
        }
        if matches!(response.status, 301 | 302 | 303 | 307 | 308) {
            if let Some(location) = response.location {
                if redirects >= MAX_REDIRECTS {
                    return Err(NativeToolUnavailable(DOWNLOAD_FAILURE.to_string()));
                }
                current = redirect_url(&current, &location);
                trusted_url(&current)?;
                redirects += 1;
                continue;
            }
        }
        if (200..300).contains(&response.status) {
            return Ok(response.body);
        }
        return Err(NativeToolUnavailable(DOWNLOAD_FAILURE.to_string()));
    }
}

pub fn download(url: &str, socket_timeout: Duration, deadline: Duration) -> Result<Vec<u8>, NativeToolUnavailable> {
    download_with_transport(url, socket_timeout, deadline, &CurlTransport)
}
