use std::time::Duration;

use crate::services::native_tools::processes::run_process;

use super::downloader::{
    ARTIFACT_LIMIT_IN_BYTES, DOWNLOAD_FAILURE, HEADER_LIMIT, HttpResponse, HttpTransport, NativeToolUnavailable,
    READ_CHUNK_IN_BYTES, SIZE_LIMIT, unavailable,
};

fn parse_response(payload: &[u8]) -> Option<HttpResponse> {
    let end = payload
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .map(|position| position + 4)
        .or_else(|| {
            payload
                .windows(2)
                .position(|window| window == b"\n\n")
                .map(|position| position + 2)
        })?;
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

fn command(url: &str, timeout: Duration, socket_timeout: Duration) -> Vec<String> {
    let command = format!(
        "curl --fail --silent --show-error --include --max-time {:.3} --connect-timeout {:.3} \
         --max-filesize {} --request GET {}",
        timeout.as_secs_f64(),
        socket_timeout.as_secs_f64(),
        ARTIFACT_LIMIT_IN_BYTES + 1,
        url
    );
    command.split(' ').map(str::to_string).collect()
}

impl HttpTransport for super::downloader::CurlTransport {
    fn get(
        &self,
        url: &str,
        timeout: Duration,
        socket_timeout: Duration,
    ) -> Result<HttpResponse, NativeToolUnavailable> {
        let result = run_process(
            &command(url, timeout, socket_timeout),
            &std::env::temp_dir(),
            timeout.as_secs_f64(),
            ARTIFACT_LIMIT_IN_BYTES + HEADER_LIMIT + READ_CHUNK_IN_BYTES,
        );
        if result.problem.as_deref() == Some("native tool timed out") {
            return Err(unavailable("native tool timed out"));
        }
        if result.returncode == Some(63) || result.problem.as_deref() == Some("native tool exceeded the output limit") {
            return Err(unavailable(SIZE_LIMIT));
        }
        let response = parse_response(&result.stdout).ok_or_else(|| unavailable(DOWNLOAD_FAILURE))?;
        if response.body.len() > ARTIFACT_LIMIT_IN_BYTES {
            return Err(unavailable(SIZE_LIMIT));
        }
        if result.problem.is_some() || result.returncode != Some(0) {
            return Err(unavailable(DOWNLOAD_FAILURE));
        }
        Ok(response)
    }
}
