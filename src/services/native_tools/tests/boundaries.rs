use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::*;
use crate::services::native_tools::downloader::{
    ARTIFACT_LIMIT_IN_BYTES, DOWNLOAD_FAILURE, HttpResponse, HttpTransport, SIZE_LIMIT, UNTRUSTED_URL,
    download_with_transport,
};
use crate::services::native_tools::processes::run_process;
use crate::services::test_support::TestDirectory;

type Response = Result<HttpResponse, NativeToolUnavailable>;

struct FakeTransport(Mutex<(VecDeque<Response>, Vec<String>)>);

impl FakeTransport {
    fn new(responses: Vec<Response>) -> Self {
        Self(Mutex::new((responses.into(), Vec::new())))
    }

    fn calls(&self) -> Vec<String> {
        self.0.lock().unwrap().1.clone()
    }
}

impl HttpTransport for FakeTransport {
    fn get(
        &self,
        url: &str,
        _timeout: Duration,
        _socket_timeout: Duration,
    ) -> Result<HttpResponse, NativeToolUnavailable> {
        let mut state = self.0.lock().unwrap();
        state.1.push(url.to_string());
        state
            .0
            .pop_front()
            .unwrap_or_else(|| Err(NativeToolUnavailable(DOWNLOAD_FAILURE.to_string())))
    }
}

fn response(status: u16, location: Option<&str>, body: &[u8]) -> HttpResponse {
    HttpResponse {
        status,
        location: location.map(str::to_string),
        body: body.to_vec(),
    }
}

fn download(transport: &dyn HttpTransport) -> Result<Vec<u8>, NativeToolUnavailable> {
    download_with_transport(FIXTURE_URL, Duration::from_secs(1), Duration::from_secs(5), transport)
}

fn failure(transport: &dyn HttpTransport) -> NativeToolUnavailable {
    download(transport).unwrap_err()
}

#[test]
fn downloads_follow_only_trusted_redirects() {
    let transport = FakeTransport::new(vec![
        Ok(response(
            302,
            Some("https://release-assets.githubusercontent.com/pinned"),
            b"ignored",
        )),
        Ok(response(200, None, b"abc")),
    ]);
    assert_eq!(download(&transport).unwrap(), b"abc");
    assert_eq!(
        transport.calls(),
        vec![
            FIXTURE_URL.to_string(),
            "https://release-assets.githubusercontent.com/pinned".to_string(),
        ]
    );
    let untrusted = FakeTransport::new(vec![Ok(response(302, Some("https://untrusted.invalid/pinned"), b""))]);
    assert_eq!(failure(&untrusted).0, UNTRUSTED_URL);
    assert_eq!(untrusted.calls(), vec![FIXTURE_URL.to_string()]);
}

#[test]
fn downloads_reject_empty_and_non_https_redirect_locations() {
    for empty in ["", "   "] {
        let transport = FakeTransport::new(vec![Ok(response(302, Some(empty), b""))]);
        assert_eq!(failure(&transport).0, DOWNLOAD_FAILURE);
        assert_eq!(transport.calls(), vec![FIXTURE_URL.to_string()]);
    }
    for non_https in [
        "http://github.com/google/osv-scanner/releases/download/v2.7.0/fixture",
        "HTTP://github.com/google/osv-scanner/releases/download/v2.7.0/fixture",
        "file:///etc/passwd",
        "ftp://github.com/pinned",
    ] {
        let transport = FakeTransport::new(vec![Ok(response(302, Some(non_https), b""))]);
        assert_eq!(failure(&transport).0, UNTRUSTED_URL);
        assert_eq!(transport.calls(), vec![FIXTURE_URL.to_string()]);
    }
}

fn assert_redirect(start: &str, location: &str, expected: &str) {
    let transport = FakeTransport::new(vec![
        Ok(response(302, Some(location), b"")),
        Ok(response(200, None, b"ok")),
    ]);
    let body = download_with_transport(start, Duration::from_secs(1), Duration::from_secs(5), &transport).unwrap();
    assert_eq!(body, b"ok");
    assert_eq!(transport.calls(), vec![start.to_string(), expected.to_string()]);
}

#[test]
fn downloads_resolve_relative_redirects_like_python() {
    let with_slashes = "https://github.com/org/repo/fixture?a=/b/c#d/e";
    assert_redirect(with_slashes, "?token=1", "https://github.com/org/repo/fixture?token=1");
    assert_redirect(
        "https://github.com/org/repo/fixture?a=1#old",
        "#new",
        "https://github.com/org/repo/fixture?a=1#new",
    );
    assert_redirect(with_slashes, "next", "https://github.com/org/repo/next");
    assert_redirect(
        "https://github.com/fixture?a=/b/c#d/e",
        "next",
        "https://github.com/next",
    );
    assert_redirect(with_slashes, "/other/path", "https://github.com/other/path");
}

#[test]
fn downloads_reject_untrusted_initial_urls() {
    let initial = FakeTransport::new(Vec::new());
    let error = download_with_transport(
        "https://github.com.evil.invalid/pinned",
        Duration::from_secs(1),
        Duration::from_secs(5),
        &initial,
    )
    .unwrap_err();
    assert_eq!(error.0, UNTRUSTED_URL);
    assert!(initial.calls().is_empty());
}

#[test]
fn downloads_enforce_size_status_and_redirect_bounds() {
    let exact = FakeTransport::new(vec![Ok(response(200, None, &vec![b'x'; ARTIFACT_LIMIT_IN_BYTES]))]);
    assert_eq!(download(&exact).unwrap().len(), ARTIFACT_LIMIT_IN_BYTES);
    let oversized = FakeTransport::new(vec![Ok(response(200, None, &vec![b'x'; ARTIFACT_LIMIT_IN_BYTES + 1]))]);
    assert_eq!(failure(&oversized).0, SIZE_LIMIT);
    let missing = FakeTransport::new(vec![Ok(response(404, None, b"secret"))]);
    assert_eq!(failure(&missing).0, DOWNLOAD_FAILURE);
    let redirects = FakeTransport::new(vec![
        Ok(response(302, Some(FIXTURE_URL), b"")),
        Ok(response(302, Some(FIXTURE_URL), b"")),
        Ok(response(302, Some(FIXTURE_URL), b"")),
    ]);
    assert_eq!(failure(&redirects).0, DOWNLOAD_FAILURE);
    assert_eq!(redirects.calls().len(), 3);
}

#[test]
fn process_boundary_caps_combined_output_and_sanitizes_start_failures() {
    let directory = TestDirectory::new("pristine-native-tools-test");
    let command = vec![
        "/bin/sh".to_string(),
        "-c".to_string(),
        "printf aaaaaaaaaaaaaaaa; printf bbbbbbbbbbbbbbbbb >&2".to_string(),
    ];
    let exact = run_process(&command, directory.path(), 5.0, 33);
    assert_eq!(exact.problem, None);
    assert_eq!(exact.stdout.len() + exact.stderr.len(), 33);
    let capped = run_process(&command, directory.path(), 5.0, 32);
    assert_eq!(capped.problem.as_deref(), Some("native tool exceeded the output limit"));
    assert!(capped.stdout.len() + capped.stderr.len() <= 32);
    let missing = run_process(&["/missing/pristine-native-tool"], directory.path(), 5.0, 1024);
    assert_eq!(missing.problem.as_deref(), Some("native tool could not start"));
    let invalid = run_process(&["/bin/sh"], directory.path(), f64::NAN, 1024);
    assert!(invalid.problem.unwrap().contains("bounds"));
}

#[test]
fn process_deadline_kills_and_reaps_the_group() {
    let directory = TestDirectory::new("pristine-native-tools-test");
    let started = Instant::now();
    let result = run_process(&["/bin/sh", "-c", "sleep 30"], directory.path(), 0.05, 1024);
    assert_eq!(result.problem.as_deref(), Some("native tool timed out"));
    assert_eq!(result.returncode, Some(-9));
    assert!(started.elapsed() < Duration::from_secs(3));
}
