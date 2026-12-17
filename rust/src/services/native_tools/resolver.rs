use std::path::{Path, PathBuf};

use crate::services::native_tools::artifacts::{ReleaseArtifact, cached_executable, download_artifact};
use crate::services::native_tools::downloader::NativeToolUnavailable;
use crate::services::native_tools::paths::native_cache_directory;
use crate::services::native_tools::processes::{ProcessResult, run_process};

pub const VERSION_TIMEOUT_IN_SECONDS: f64 = 5.0;
pub const VERSION_OUTPUT_LIMIT_IN_BYTES: usize = 4096;
pub const OSV_RELEASE_URL: &str = "https://github.com/google/osv-scanner/releases/download/v2.7.0/";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolRelease {
    pub name: String,
    pub version: String,
    pub artifacts: Vec<ReleaseArtifact>,
}

impl ToolRelease {
    pub fn new(name: impl Into<String>, version: impl Into<String>, artifacts: Vec<ReleaseArtifact>) -> Self {
        Self {
            name: name.into(),
            version: version.into(),
            artifacts,
        }
    }
}

pub fn default_releases() -> Vec<ToolRelease> {
    vec![ToolRelease::new(
        "osv-scanner",
        "2.7.0",
        vec![
            ReleaseArtifact::new(
                "Darwin",
                "x86_64",
                format!("{OSV_RELEASE_URL}osv-scanner_darwin_amd64"),
                "e82c5df7ab0a42dff29a1cd0660711447b56b4c0483ff66ad8634df10fd81a45",
            ),
            ReleaseArtifact::new(
                "Darwin",
                "arm64",
                format!("{OSV_RELEASE_URL}osv-scanner_darwin_arm64"),
                "d4926ef8da134332543be276dff157e4c170f99ad91fc48e89448a8816bdf70b",
            ),
            ReleaseArtifact::new(
                "Linux",
                "x86_64",
                format!("{OSV_RELEASE_URL}osv-scanner_linux_amd64"),
                "160c6253e2922e9e0a6a9771c5c4c40a4b3c6090b34a3cdd5e80c96cc2e4218b",
            ),
            ReleaseArtifact::new(
                "Linux",
                "arm64",
                format!("{OSV_RELEASE_URL}osv-scanner_linux_arm64"),
                "4061ef4c021ed3c47f203b818f337e351336cc5cd67c0274fc36bd1dfc728dd7",
            ),
        ],
    )]
}

type Finder = dyn Fn(&str) -> Option<PathBuf> + Send + Sync;
type Runner = dyn Fn(&[String], &Path, f64, usize) -> ProcessResult + Send + Sync;
type Download = dyn Fn(&str) -> Result<Vec<u8>, NativeToolUnavailable> + Send + Sync;

pub struct NativeBoundaries {
    finder: Box<Finder>,
    runner: Box<Runner>,
    download: Box<Download>,
}

impl NativeBoundaries {
    pub fn new<F, R, D>(finder: F, runner: R, download: D) -> Self
    where
        F: Fn(&str) -> Option<PathBuf> + Send + Sync + 'static,
        R: Fn(&[String], &Path, f64, usize) -> ProcessResult + Send + Sync + 'static,
        D: Fn(&str) -> Result<Vec<u8>, NativeToolUnavailable> + Send + Sync + 'static,
    {
        Self {
            finder: Box::new(finder),
            runner: Box::new(runner),
            download: Box::new(download),
        }
    }
}

impl Default for NativeBoundaries {
    fn default() -> Self {
        Self::new(find_installed, run_process, download_artifact)
    }
}

pub struct NativeToolResolver {
    cache_directory: PathBuf,
    system: String,
    machine: String,
    releases: Vec<ToolRelease>,
    boundaries: NativeBoundaries,
}

impl NativeToolResolver {
    pub fn new(cache_directory: impl Into<PathBuf>, system: impl Into<String>, machine: impl Into<String>) -> Self {
        Self::with_boundaries(
            cache_directory,
            system,
            machine,
            default_releases(),
            NativeBoundaries::default(),
        )
    }

    pub fn with_boundaries(
        cache_directory: impl Into<PathBuf>,
        system: impl Into<String>,
        machine: impl Into<String>,
        releases: Vec<ToolRelease>,
        boundaries: NativeBoundaries,
    ) -> Self {
        let cache_directory = cache_directory.into();
        let cache_directory = if cache_directory.is_absolute() {
            cache_directory
        } else {
            std::env::current_dir()
                .map(|directory| directory.join(&cache_directory))
                .unwrap_or(cache_directory)
        };
        let machine = machine.into();
        Self {
            cache_directory,
            system: system.into(),
            machine: if machine == "aarch64" {
                "arm64".to_string()
            } else {
                machine
            },
            releases,
            boundaries,
        }
    }

    fn compatible_installed(&self, release: &ToolRelease) -> Option<String> {
        let installed = (self.boundaries.finder)(&release.name)?;
        let executable = installed.canonicalize().ok()?;
        let cache = self
            .cache_directory
            .canonicalize()
            .unwrap_or_else(|_| self.cache_directory.clone());
        if executable.starts_with(cache) {
            return None;
        }
        let executable = executable.into_os_string().into_string().ok()?;
        let command = vec![executable.clone(), "--version".to_string()];
        let cwd = self.cache_directory.parent().unwrap_or(Path::new("/"));
        let result = (self.boundaries.runner)(&command, cwd, VERSION_TIMEOUT_IN_SECONDS, VERSION_OUTPUT_LIMIT_IN_BYTES);
        let expected = format!("{} version: {}", release.name, release.version);
        let first_line = result.stdout.split(|byte| *byte == b'\n').next().unwrap_or_default();
        let first_line = first_line.strip_suffix(b"\r").unwrap_or(first_line);
        if result.problem.is_none() && result.returncode == Some(0) && first_line == expected.as_bytes() {
            Some(executable)
        } else {
            None
        }
    }

    pub fn resolve_tool(&self, name: &str) -> Result<String, NativeToolUnavailable> {
        let release = self
            .releases
            .iter()
            .find(|release| release.name == name)
            .ok_or_else(|| NativeToolUnavailable("native tool is not supported".to_string()))?;
        let artifact = release
            .artifacts
            .iter()
            .find(|artifact| artifact.system == self.system && artifact.machine == self.machine)
            .ok_or_else(|| {
                NativeToolUnavailable(
                    "native tool platform is unsupported; use macOS or Linux on arm64 or x86_64".to_string(),
                )
            })?;
        if let Some(installed) = self.compatible_installed(release) {
            return Ok(installed);
        }
        cached_executable(artifact, &self.cache_directory, |url| (self.boundaries.download)(url))
    }
}

#[cfg(unix)]
fn executable_file(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata()
        .map(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

#[cfg(not(unix))]
fn executable_file(path: &Path) -> bool {
    path.is_file()
}

fn find_installed(name: &str) -> Option<PathBuf> {
    let path = Path::new(name);
    if path.components().count() > 1 {
        return executable_file(path).then(|| path.to_path_buf());
    }
    std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths)
            .map(|directory| directory.join(name))
            .find(|candidate| executable_file(candidate))
    })
}

pub fn resolve_tool(name: &str) -> Result<String, NativeToolUnavailable> {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| NativeToolUnavailable("native tool home directory is unavailable".to_string()))?;
    if !home.is_absolute() {
        return Err(NativeToolUnavailable(
            "native tools require an absolute home directory".to_string(),
        ));
    }
    let system = match std::env::consts::OS {
        "macos" => "Darwin",
        "linux" => "Linux",
        other => other,
    };
    NativeToolResolver::new(native_cache_directory(&home), system, std::env::consts::ARCH).resolve_tool(name)
}
