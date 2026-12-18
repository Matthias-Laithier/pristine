use std::fs;
use std::path::{Path, PathBuf};

use super::{LOCKFILE_LIMIT_IN_BYTES, PATH_LIMIT_IN_BYTES, ScannerResult};

fn symlink(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|metadata| metadata.file_type().is_symlink())
        .unwrap_or(false)
}

#[cfg(unix)]
fn path_bytes(path: &Path) -> usize {
    use std::os::unix::ffi::OsStrExt;
    path.as_os_str().as_bytes().len()
}

#[cfg(not(unix))]
fn path_bytes(path: &Path) -> usize {
    path.as_os_str().to_string_lossy().len()
}

fn printable_path(path: &Path) -> bool {
    path.to_str().is_some_and(|path| {
        path.chars()
            .all(|character| character == ' ' || (!character.is_control() && !character.is_whitespace()))
    })
}

pub(super) fn validated_lockfile(path: &Path) -> Result<PathBuf, ScannerResult> {
    if symlink(path) {
        return Err(ScannerResult::failure("symlink audit paths are not supported"));
    }
    let lockfile = if fs::metadata(path).map(|meta| meta.is_dir()).unwrap_or(false) {
        path.join("uv.lock")
    } else {
        path.to_path_buf()
    };
    if lockfile.file_name().and_then(|name| name.to_str()) != Some("uv.lock") {
        return Err(ScannerResult::failure("only a root uv.lock file is supported"));
    }
    if symlink(&lockfile) {
        return Err(ScannerResult::failure("symlink uv.lock files are not supported"));
    }
    let resolved = lockfile.canonicalize().map_err(|_| super::input_failure())?;
    if path_bytes(&resolved) > PATH_LIMIT_IN_BYTES || !printable_path(&resolved) {
        return Err(ScannerResult::failure("the lockfile path exceeds supported bounds"));
    }
    let metadata = fs::metadata(&resolved).map_err(|_| super::input_failure())?;
    if !metadata.file_type().is_file() {
        return Err(ScannerResult::failure("uv.lock must be a regular file"));
    }
    if metadata.len() > LOCKFILE_LIMIT_IN_BYTES {
        return Err(ScannerResult::failure("uv.lock exceeds the scanner input limit"));
    }
    Ok(resolved)
}
