use std::fmt;
use std::time::{Duration, Instant};

pub const ARTIFACT_LIMIT_IN_BYTES: usize = 64 * 1024 * 1024;
pub const READ_CHUNK_IN_BYTES: usize = 65_536;
pub const TRUSTED_ORIGINS: [&str; 2] = ["https://github.com/", "https://release-assets.githubusercontent.com/"];
pub const DOWNLOAD_FAILURE: &str = "native tool download failed; check HTTPS connectivity and retry";
pub const UNTRUSTED_URL: &str = "native tool release URL is not trusted";
pub const INVALID_RESPONSE: &str = "native tool release response is not HTTPS";
pub const SIZE_LIMIT: &str = "native tool release exceeded the download size limit";
pub const FAILURE_MESSAGES: [&str; 4] = [DOWNLOAD_FAILURE, UNTRUSTED_URL, INVALID_RESPONSE, SIZE_LIMIT];
pub(crate) const HEADER_LIMIT: usize = 64 * 1024;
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

pub(crate) fn unavailable(message: &str) -> NativeToolUnavailable {
    NativeToolUnavailable(message.to_string())
}

pub fn trusted_url(url: &str) -> Result<(), NativeToolUnavailable> {
    TRUSTED_ORIGINS
        .iter()
        .any(|origin| url.starts_with(origin))
        .then_some(())
        .ok_or_else(|| unavailable(UNTRUSTED_URL))
}

fn advance(
    current: &mut String,
    redirects: &mut usize,
    response: HttpResponse,
) -> Result<Option<Vec<u8>>, NativeToolUnavailable> {
    let HttpResponse { status, location, body } = response;
    if body.len() > ARTIFACT_LIMIT_IN_BYTES {
        return Err(unavailable(SIZE_LIMIT));
    }
    if matches!(status, 301 | 302 | 303 | 307 | 308) {
        let Some(location) = location.filter(|_| *redirects < MAX_REDIRECTS) else {
            return Err(unavailable(DOWNLOAD_FAILURE));
        };
        *current = redirect_url(current, &location);
        *redirects += 1;
        return Ok(None);
    }
    if (200..300).contains(&status) {
        return Ok(Some(body));
    }
    Err(unavailable(DOWNLOAD_FAILURE))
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
    let Some(authority) = authority(current) else {
        return location.to_string();
    };
    if location.starts_with("//") {
        return format!("https:{location}");
    }
    if location.starts_with('/') {
        return format!("https://{authority}{location}");
    }
    let base = current.rsplit_once('/').map(|(base, _)| base).unwrap_or(current);
    format!("{base}/{location}")
}

pub fn download_with_transport(
    url: &str,
    socket_timeout: Duration,
    deadline: Duration,
    transport: &dyn HttpTransport,
) -> Result<Vec<u8>, NativeToolUnavailable> {
    if socket_timeout.is_zero() || deadline.is_zero() {
        return Err(unavailable(DOWNLOAD_FAILURE));
    }
    let started = Instant::now();
    let mut current = url.to_string();
    let mut redirects = 0;
    loop {
        trusted_url(&current)?;
        let remaining = deadline.saturating_sub(started.elapsed());
        if remaining.is_zero() {
            return Err(unavailable("native tool timed out"));
        }
        let response = transport.get(&current, remaining, socket_timeout.min(remaining))?;
        if let Some(body) = advance(&mut current, &mut redirects, response)? {
            return Ok(body);
        }
    }
}

pub fn download(url: &str, socket_timeout: Duration, deadline: Duration) -> Result<Vec<u8>, NativeToolUnavailable> {
    download_with_transport(url, socket_timeout, deadline, &CurlTransport)
}
