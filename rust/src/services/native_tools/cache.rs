use std::fs;
use std::path::Path;
use std::sync::OnceLock;

use crate::services::native_tools::downloader::{NativeToolUnavailable, unavailable};
use crate::services::native_tools::processes::run_process;

pub const PRIVATE_MODE: u32 = 0o700;
const CACHE_FAILURE: &str = "native tool lookup or cache failed; repair PATH or remove private cache and retry";

pub(crate) fn cache_failure() -> NativeToolUnavailable {
    unavailable(CACHE_FAILURE)
}

#[cfg(unix)]
pub(crate) fn current_uid() -> Option<u32> {
    static UID: OnceLock<Option<u32>> = OnceLock::new();
    *UID.get_or_init(|| {
        let result = run_process(&["/usr/bin/id", "-u"], Path::new("/"), 5.0, 64);
        if result.problem.is_some() || result.returncode != Some(0) {
            return None;
        }
        std::str::from_utf8(&result.stdout).ok()?.trim().parse().ok()
    })
}

#[cfg(unix)]
fn owned_directory(path: &Path, private: bool) -> Result<(), NativeToolUnavailable> {
    use std::os::unix::fs::MetadataExt;

    let metadata = fs::symlink_metadata(path).map_err(|_| cache_failure())?;
    let mode = metadata.mode() & 0o777;
    if !metadata.file_type().is_dir() {
        return Err(cache_failure());
    }
    let private_ok = !private || mode == PRIVATE_MODE;
    if current_uid() != Some(metadata.uid()) || mode & 0o022 != 0 || !private_ok {
        return Err(unavailable(
            "native tool cache must be owned and private; repair its permissions and retry",
        ));
    }
    Ok(())
}

#[cfg(not(unix))]
fn owned_directory(_path: &Path, _private: bool) -> Result<(), NativeToolUnavailable> {
    Err(cache_failure())
}

pub(crate) fn cache_directory(root: &Path) -> Result<(), NativeToolUnavailable> {
    let parent = root.parent().ok_or_else(cache_failure)?;
    owned_directory(parent, false)?;
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(PRIVATE_MODE);
    }
    match builder.create(root) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(_) => return Err(cache_failure()),
    }
    owned_directory(root, true)
}
