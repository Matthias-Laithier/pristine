use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use super::*;
use crate::services::native_tools::paths::downloader_script_path;
use crate::services::native_tools::processes::ProcessResult;
use crate::services::native_tools::resolver::{NativeBoundaries, NativeToolResolver, default_releases};
use crate::services::test_support::TestDirectory;

const HASHES: [&str; 4] = [
    "e82c5df7ab0a42dff29a1cd0660711447b56b4c0483ff66ad8634df10fd81a45",
    "d4926ef8da134332543be276dff157e4c170f99ad91fc48e89448a8816bdf70b",
    "160c6253e2922e9e0a6a9771c5c4c40a4b3c6090b34a3cdd5e80c96cc2e4218b",
    "4061ef4c021ed3c47f203b818f337e351336cc5cd67c0274fc36bd1dfc728dd7",
];

type Commands = Arc<Mutex<Vec<Vec<String>>>>;

fn version(output: &[u8]) -> ProcessResult {
    ProcessResult::new(output.to_vec(), Vec::new(), Some(0), None)
}

fn tracked_boundaries(
    installed: Option<PathBuf>,
    version: ProcessResult,
    downloads: Arc<AtomicUsize>,
    commands: Commands,
) -> NativeBoundaries {
    NativeBoundaries::new(
        move |_| installed.clone(),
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
    )
}

fn setup(
    root: &Path,
    installed: Option<PathBuf>,
    version: ProcessResult,
) -> (NativeToolResolver, Arc<AtomicUsize>, Commands) {
    let downloads = Arc::new(AtomicUsize::new(0));
    let commands = Commands::default();
    let boundaries = tracked_boundaries(installed, version, downloads.clone(), commands.clone());
    let resolver = NativeToolResolver::with_boundaries(
        root.join("private-cache"),
        "Darwin",
        "arm64",
        vec![release()],
        boundaries,
    );
    (resolver, downloads, commands)
}

fn installed(directory: &TestDirectory) -> PathBuf {
    let path = directory.path().join("installed");
    fs::write(&path, b"installed").unwrap();
    path
}

#[test]
fn exact_installed_version_avoids_cache_and_network() {
    let directory = TestDirectory::new("pristine-native-tools-test");
    let installed = installed(&directory);
    let (resolver, downloads, commands) = setup(
        directory.path(),
        Some(installed.clone()),
        version(b"osv-scanner version: 2.7.0\nmetadata\n"),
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
        version(b"osv-scanner version: 2.6.0\n"),
        ProcessResult::new(
            b"osv-scanner version: 2.7.0\n".to_vec(),
            Vec::new(),
            Some(0),
            Some("native tool timed out".to_string()),
        ),
    ] {
        let directory = TestDirectory::new("pristine-native-tools-test");
        let (resolver, downloads, _) = setup(directory.path(), Some(installed(&directory)), version);
        assert_eq!(fs::read(resolver.resolve_tool("osv-scanner").unwrap()).unwrap(), b"abc");
        assert_eq!(downloads.load(Ordering::Relaxed), 1);
    }
}

#[cfg(unix)]
#[test]
fn cache_path_alias_is_not_probed_or_executed() {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt, symlink};

    let directory = TestDirectory::new("pristine-native-tools-test");
    let cache = directory.path().join("private-cache");
    fs::DirBuilder::new().mode(0o700).create(&cache).unwrap();
    let cached = cache.join(FIXTURE_DIGEST);
    fs::write(&cached, b"ab").unwrap();
    fs::set_permissions(&cached, fs::Permissions::from_mode(0o700)).unwrap();
    let installed = directory.path().join("installed");
    symlink(&cached, &installed).unwrap();
    let (resolver, downloads, commands) = setup(directory.path(), Some(installed), version(b""));
    assert!(resolver.resolve_tool("osv-scanner").unwrap_err().0.contains("corrupt"));
    assert!(commands.lock().unwrap().is_empty());
    assert_eq!(downloads.load(Ordering::Relaxed), 0);
}

#[test]
fn catalog_preserves_the_exact_pin() {
    let releases = default_releases();
    assert_eq!(releases.len(), 1);
    assert_eq!(releases[0].version, "2.7.0");
    let hashes: Vec<&str> = releases[0]
        .artifacts
        .iter()
        .map(|artifact| artifact.sha256.as_str())
        .collect();
    assert_eq!(hashes, HASHES);
    assert!(downloader_script_path().ends_with("downloader.rs"));
}

#[test]
fn unsupported_platform_preserves_the_exact_pin() {
    let directory = TestDirectory::new("pristine-native-tools-test");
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
