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
        let Some(location) = location
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty() && *redirects < MAX_REDIRECTS)
        else {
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

fn has_uri_scheme(location: &str) -> bool {
    let Some((scheme, _)) = location.split_once(':') else {
        return false;
    };
    let mut bytes = scheme.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    first.is_ascii_alphabetic() && bytes.all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'-' | b'.'))
}

fn split_authority_and_path(url: &str) -> Option<(&str, &str)> {
    let rest = url.strip_prefix("https://")?;
    let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
    (!authority.is_empty()).then_some((authority, path))
}

fn redirect_url(current: &str, location: &str) -> String {
    if has_uri_scheme(location) {
        return location.to_string();
    }
    if location.starts_with("//") {
        return format!("https:{location}");
    }
    let without_fragment = current.split_once('#').map_or(current, |(before, _)| before);
    if location.starts_with('#') {
        return format!("{without_fragment}{location}");
    }
    let without_query = without_fragment
        .split_once('?')
        .map_or(without_fragment, |(before, _)| before);
    if location.starts_with('?') {
        return format!("{without_query}{location}");
    }
    let Some((authority, path)) = split_authority_and_path(without_query) else {
        return location.to_string();
    };
    if location.starts_with('/') {
        return format!("https://{authority}{location}");
    }
    match path.rsplit_once('/') {
        Some((dir, _)) if !dir.is_empty() => format!("https://{authority}/{dir}/{location}"),
        _ => format!("https://{authority}/{location}"),
    }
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
