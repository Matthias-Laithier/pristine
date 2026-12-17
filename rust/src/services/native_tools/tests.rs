use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Barrier, Mutex};
use std::time::{Duration, Instant};

use crate::services::native_tools::artifacts::{ReleaseArtifact, cached_executable};
use crate::services::native_tools::downloader::{
    ARTIFACT_LIMIT_IN_BYTES, DOWNLOAD_FAILURE, HttpResponse, HttpTransport, NativeToolUnavailable, SIZE_LIMIT,
    UNTRUSTED_URL, download_with_transport,
};
use crate::services::native_tools::paths::downloader_script_path;
use crate::services::native_tools::processes::{ProcessResult, run_process};
use crate::services::native_tools::resolver::{NativeBoundaries, NativeToolResolver, ToolRelease, default_releases};

const FIXTURE_URL: &str = "https://github.com/google/osv-scanner/releases/download/v2.7.0/fixture";
const FIXTURE_DIGEST: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
static DIRECTORY_ID: AtomicUsize = AtomicUsize::new(0);

struct TestDirectory {
    path: PathBuf,
}

impl TestDirectory {
    fn new() -> Self {
        let identifier = DIRECTORY_ID.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "pristine-native-tools-test-{}-{identifier}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TestDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn artifact() -> ReleaseArtifact {
    ReleaseArtifact::new("Darwin", "arm64", FIXTURE_URL, FIXTURE_DIGEST)
}

fn release() -> ToolRelease {
    ToolRelease::new("osv-scanner", "2.7.0", vec![artifact()])
}

struct FakeTransport {
    responses: Mutex<VecDeque<Result<HttpResponse, NativeToolUnavailable>>>,
    calls: Mutex<Vec<String>>,
}

impl FakeTransport {
    fn new(responses: Vec<Result<HttpResponse, NativeToolUnavailable>>) -> Self {
        Self {
            responses: Mutex::new(responses.into()),
            calls: Mutex::new(Vec::new()),
        }
    }

    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
}

impl HttpTransport for FakeTransport {
    fn get(
        &self,
        url: &str,
        _timeout: Duration,
        _socket_timeout: Duration,
    ) -> Result<HttpResponse, NativeToolUnavailable> {
        self.calls.lock().unwrap().push(url.to_string());
        self.responses
            .lock()
            .unwrap()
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
    let payload =
        download_with_transport(FIXTURE_URL, Duration::from_secs(1), Duration::from_secs(5), &transport).unwrap();
    assert_eq!(payload, b"abc");
    assert_eq!(
        transport.calls(),
        vec![
            FIXTURE_URL.to_string(),
            "https://release-assets.githubusercontent.com/pinned".to_string(),
        ]
    );

    let untrusted = FakeTransport::new(vec![Ok(response(302, Some("https://untrusted.invalid/pinned"), b""))]);
    let error =
        download_with_transport(FIXTURE_URL, Duration::from_secs(1), Duration::from_secs(5), &untrusted).unwrap_err();
    assert_eq!(error.0, UNTRUSTED_URL);
    assert_eq!(untrusted.calls(), vec![FIXTURE_URL.to_string()]);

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
    let payload = download_with_transport(FIXTURE_URL, Duration::from_secs(1), Duration::from_secs(5), &exact).unwrap();
    assert_eq!(payload.len(), ARTIFACT_LIMIT_IN_BYTES);

    let oversized = FakeTransport::new(vec![Ok(response(200, None, &vec![b'x'; ARTIFACT_LIMIT_IN_BYTES + 1]))]);
    let error =
        download_with_transport(FIXTURE_URL, Duration::from_secs(1), Duration::from_secs(5), &oversized).unwrap_err();
    assert_eq!(error.0, SIZE_LIMIT);

    let missing = FakeTransport::new(vec![Ok(response(404, None, b"secret"))]);
    let error =
        download_with_transport(FIXTURE_URL, Duration::from_secs(1), Duration::from_secs(5), &missing).unwrap_err();
    assert_eq!(error.0, DOWNLOAD_FAILURE);

    let redirects = FakeTransport::new(vec![
        Ok(response(302, Some(FIXTURE_URL), b"")),
        Ok(response(302, Some(FIXTURE_URL), b"")),
        Ok(response(302, Some(FIXTURE_URL), b"")),
    ]);
    let error =
        download_with_transport(FIXTURE_URL, Duration::from_secs(1), Duration::from_secs(5), &redirects).unwrap_err();
    assert_eq!(error.0, DOWNLOAD_FAILURE);
    assert_eq!(redirects.calls().len(), 3);
}

#[test]
fn artifact_cache_verifies_checksum_mode_and_offline_reuse() {
    let directory = TestDirectory::new();
    let root = directory.path().join("private-cache");
    let downloads = AtomicUsize::new(0);
    let executable = cached_executable(&artifact(), &root, |_| {
        downloads.fetch_add(1, Ordering::Relaxed);
        Ok(b"abc".to_vec())
    })
    .unwrap();
    assert_eq!(fs::read(&executable).unwrap(), b"abc");
    assert_eq!(downloads.load(Ordering::Relaxed), 1);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(fs::metadata(&root).unwrap().permissions().mode() & 0o777, 0o700);
        assert_eq!(fs::metadata(&executable).unwrap().permissions().mode() & 0o777, 0o700);
    }
    let reused = cached_executable(&artifact(), &root, |_| panic!("verified cache attempted a download")).unwrap();
    assert_eq!(reused, executable);

    fs::write(&executable, b"ab").unwrap();
    let error = cached_executable(&artifact(), &root, |_| panic!("corrupt cache attempted a download")).unwrap_err();
    assert!(error.0.contains("cache is corrupt"));
    assert_eq!(fs::read(executable).unwrap(), b"ab");
}

#[test]
fn failed_provision_leaves_no_executable_or_temporary() {
    let directory = TestDirectory::new();
    let root = directory.path().join("private-cache");
    let wrong = ReleaseArtifact::new("Darwin", "arm64", FIXTURE_URL, FIXTURE_DIGEST);
    let error = cached_executable(&wrong, &root, |_| Ok(b"different".to_vec())).unwrap_err();
    assert!(error.0.contains("release checksum failed"));
    assert_eq!(fs::read_dir(&root).unwrap().count(), 0);

    let invalid = ReleaseArtifact::new("Darwin", "arm64", FIXTURE_URL, "../outside");
    let other = directory.path().join("other-cache");
    let error = cached_executable(&invalid, &other, |_| Ok(b"abc".to_vec())).unwrap_err();
    assert!(error.0.contains("pin is invalid"));
    assert!(!other.exists());
}

#[cfg(unix)]
#[test]
fn unsafe_cache_entries_are_refused_before_download() {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt, symlink};

    let directory = TestDirectory::new();
    let root = directory.path().join("private-cache");
    fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
    symlink(directory.path().join("missing"), root.join(FIXTURE_DIGEST)).unwrap();
    let error = cached_executable(&artifact(), &root, |_| panic!("unsafe cache attempted a download")).unwrap_err();
    assert!(error.0.contains("cache entry is unsafe"));
    fs::remove_file(root.join(FIXTURE_DIGEST)).unwrap();
    fs::set_permissions(&root, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(cached_executable(&artifact(), &root, |_| Ok(b"abc".to_vec())).is_err());
}

#[test]
fn concurrent_first_use_publishes_one_complete_executable() {
    let directory = TestDirectory::new();
    let root = directory.path().join("private-cache");
    let barrier = Barrier::new(2);
    let results = std::thread::scope(|scope| {
        let mut handles = Vec::new();
        for _ in 0..2 {
            handles.push(scope.spawn(|| {
                cached_executable(&artifact(), &root, |_| {
                    barrier.wait();
                    Ok(b"abc".to_vec())
                })
            }));
        }
        handles
            .into_iter()
            .map(|handle| handle.join().unwrap())
            .collect::<Vec<_>>()
    });
    assert_eq!(results.len(), 2);
    assert!(results.iter().all(Result::is_ok));
    assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
    assert_eq!(fs::read(root.join(FIXTURE_DIGEST)).unwrap(), b"abc");
}

fn resolver(
    root: &Path,
    installed: Option<PathBuf>,
    version: ProcessResult,
    downloads: Arc<AtomicUsize>,
    commands: Arc<Mutex<Vec<Vec<String>>>>,
) -> NativeToolResolver {
    let finder_installed = installed.clone();
    let boundaries = NativeBoundaries::new(
        move |_| finder_installed.clone(),
        move |command, _cwd, timeout, limit| {
            assert_eq!(timeout, 5.0);
            assert_eq!(limit, 4096);
            commands.lock().unwrap().push(command.to_vec());
            version.clone()
        },
        move |_| {
            downloads.fetch_add(1, Ordering::Relaxed);
            Ok(b"abc".to_vec())
        },
    );
    NativeToolResolver::with_boundaries(
        root.join("private-cache"),
        "Darwin",
        "arm64",
        vec![release()],
        boundaries,
    )
}

#[test]
fn exact_installed_version_avoids_cache_and_network() {
    let directory = TestDirectory::new();
    let installed = directory.path().join("installed");
    fs::write(&installed, b"installed").unwrap();
    let downloads = Arc::new(AtomicUsize::new(0));
    let commands = Arc::new(Mutex::new(Vec::new()));
    let resolver = resolver(
        directory.path(),
        Some(installed.clone()),
        ProcessResult::new(
            b"osv-scanner version: 2.7.0\nmetadata\n".to_vec(),
            Vec::new(),
            Some(0),
            None,
        ),
        downloads.clone(),
        commands.clone(),
    );
    assert_eq!(
        resolver.resolve_tool("osv-scanner").unwrap(),
        installed.canonicalize().unwrap().to_string_lossy()
    );
    assert_eq!(downloads.load(Ordering::Relaxed), 0);
    assert_eq!(commands.lock().unwrap().len(), 1);
    assert!(!directory.path().join("private-cache").exists());
}

#[test]
fn mismatched_or_failed_version_probe_provisions_the_pin() {
    for version in [
        ProcessResult::new(b"osv-scanner version: 2.6.0\n".to_vec(), Vec::new(), Some(0), None),
        ProcessResult::new(
            b"osv-scanner version: 2.7.0\n".to_vec(),
            Vec::new(),
            Some(0),
            Some("native tool timed out".to_string()),
        ),
    ] {
        let directory = TestDirectory::new();
        let installed = directory.path().join("installed");
        fs::write(&installed, b"installed").unwrap();
        let downloads = Arc::new(AtomicUsize::new(0));
        let commands = Arc::new(Mutex::new(Vec::new()));
        let resolver = resolver(directory.path(), Some(installed), version, downloads.clone(), commands);
        let executable = resolver.resolve_tool("osv-scanner").unwrap();
        assert_eq!(fs::read(executable).unwrap(), b"abc");
        assert_eq!(downloads.load(Ordering::Relaxed), 1);
    }
}

#[cfg(unix)]
#[test]
fn cache_path_alias_is_not_probed_or_executed() {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt, symlink};

    let directory = TestDirectory::new();
    let cache = directory.path().join("private-cache");
    fs::DirBuilder::new().mode(0o700).create(&cache).unwrap();
    let cached = cache.join(FIXTURE_DIGEST);
    fs::write(&cached, b"ab").unwrap();
    fs::set_permissions(&cached, fs::Permissions::from_mode(0o700)).unwrap();
    let installed = directory.path().join("installed");
    symlink(&cached, &installed).unwrap();
    let downloads = Arc::new(AtomicUsize::new(0));
    let commands = Arc::new(Mutex::new(Vec::new()));
    let resolver = resolver(
        directory.path(),
        Some(installed),
        ProcessResult::new(Vec::new(), Vec::new(), Some(0), None),
        downloads.clone(),
        commands.clone(),
    );
    assert!(resolver.resolve_tool("osv-scanner").unwrap_err().0.contains("corrupt"));
    assert!(commands.lock().unwrap().is_empty());
    assert_eq!(downloads.load(Ordering::Relaxed), 0);
}

#[test]
fn catalog_and_platform_checks_preserve_the_exact_pin() {
    let releases = default_releases();
    assert_eq!(releases.len(), 1);
    assert_eq!(releases[0].version, "2.7.0");
    let hashes: Vec<&str> = releases[0]
        .artifacts
        .iter()
        .map(|artifact| artifact.sha256.as_str())
        .collect();
    assert_eq!(
        hashes,
        vec![
            "e82c5df7ab0a42dff29a1cd0660711447b56b4c0483ff66ad8634df10fd81a45",
            "d4926ef8da134332543be276dff157e4c170f99ad91fc48e89448a8816bdf70b",
            "160c6253e2922e9e0a6a9771c5c4c40a4b3c6090b34a3cdd5e80c96cc2e4218b",
            "4061ef4c021ed3c47f203b818f337e351336cc5cd67c0274fc36bd1dfc728dd7",
        ]
    );
    assert!(downloader_script_path().ends_with("downloader.rs"));

    let directory = TestDirectory::new();
    let probes = Arc::new(AtomicUsize::new(0));
    let finder_probes = probes.clone();
    let download_probes = probes.clone();
    let boundaries = NativeBoundaries::new(
        move |_| {
            finder_probes.fetch_add(1, Ordering::Relaxed);
            None
        },
        |_, _, _, _| panic!("unsupported platform ran a process"),
        move |_| {
            download_probes.fetch_add(1, Ordering::Relaxed);
            Ok(b"abc".to_vec())
        },
    );
    let resolver = NativeToolResolver::with_boundaries(
        directory.path().join("cache"),
        "Windows",
        "arm64",
        default_releases(),
        boundaries,
    );
    assert!(resolver.resolve_tool("osv-scanner").unwrap_err().0.contains("platform"));
    assert_eq!(probes.load(Ordering::Relaxed), 0);
}

#[test]
fn process_boundary_caps_combined_output_and_sanitizes_start_failures() {
    let directory = TestDirectory::new();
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
    let directory = TestDirectory::new();
    let started = Instant::now();
    let result = run_process(&["/bin/sh", "-c", "sleep 30"], directory.path(), 0.05, 1024);
    assert_eq!(result.problem.as_deref(), Some("native tool timed out"));
    assert_eq!(result.returncode, Some(-9));
    assert!(started.elapsed() < Duration::from_secs(3));
}
