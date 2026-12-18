mod artifacts;
mod boundaries;
mod processes;
mod resolver;
mod transport;

use std::path::Path;

use crate::services::native_tools::artifacts::{ReleaseArtifact, cached_executable};
use crate::services::native_tools::downloader::NativeToolUnavailable;
use crate::services::native_tools::resolver::ToolRelease;

const FIXTURE_URL: &str = "https://github.com/google/osv-scanner/releases/download/v2.7.0/fixture";
const FIXTURE_DIGEST: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

fn artifact() -> ReleaseArtifact {
    ReleaseArtifact::new("Darwin", "arm64", FIXTURE_URL, FIXTURE_DIGEST)
}

fn release() -> ToolRelease {
    ToolRelease::new("osv-scanner", "2.7.0", vec![artifact()])
}

fn cached<F>(root: &Path, download: F) -> Result<String, NativeToolUnavailable>
where
    F: Fn(&str) -> Result<Vec<u8>, NativeToolUnavailable>,
{
    cached_executable(&artifact(), root, download)
}
