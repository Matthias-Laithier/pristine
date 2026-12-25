use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

const TEMPORARY_SUFFIX: &str = ".tmp";
const LOCK_ATTEMPTS: usize = 20;
const LOCK_RETRY_DELAY: Duration = Duration::from_millis(5);
static TEMPORARY_ID: AtomicU64 = AtomicU64::new(0);

pub(crate) fn ensure_gitignore(cache_directory: &Path) -> std::io::Result<()> {
    let path = cache_directory.join(".gitignore");
    if fs::read(&path).map(|payload| payload == b"*\n").unwrap_or(false) {
        return Ok(());
    }
    atomic_write(&path, b"*\n")
}

pub(crate) struct StoreLock {
    _file: fs::File,
}

pub(crate) fn acquire_store_lock(store_path: &Path) -> Option<StoreLock> {
    let name = format!(".{}.lock", store_path.file_name()?.to_string_lossy());
    let lock_path = store_path.with_file_name(name);
    let file = open_lock_file(&lock_path).ok()?;
    for attempt in 0..LOCK_ATTEMPTS {
        match file.try_lock() {
            Ok(()) => return Some(StoreLock { _file: file }),
            Err(fs::TryLockError::WouldBlock) if attempt + 1 < LOCK_ATTEMPTS => {
                std::thread::sleep(LOCK_RETRY_DELAY);
            }
            Err(_) => return None,
        }
    }
    None
}

#[cfg(unix)]
fn open_lock_file(path: &Path) -> std::io::Result<fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(path)
}

#[cfg(not(unix))]
fn open_lock_file(path: &Path) -> std::io::Result<fs::File> {
    OpenOptions::new().write(true).create(true).truncate(false).open(path)
}

#[cfg(unix)]
fn temporary_file(path: &Path) -> std::io::Result<fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)
}

#[cfg(not(unix))]
fn temporary_file(path: &Path) -> std::io::Result<fs::File> {
    OpenOptions::new().write(true).create_new(true).open(path)
}

pub(crate) fn atomic_write(target: &Path, payload: &[u8]) -> std::io::Result<()> {
    let name = format!(
        ".{}.{}.{}{}",
        target.file_name().unwrap_or_default().to_string_lossy(),
        std::process::id(),
        TEMPORARY_ID.fetch_add(1, Ordering::Relaxed),
        TEMPORARY_SUFFIX
    );
    let temporary = target.with_file_name(name);
    let mut file = temporary_file(&temporary)?;
    let result = (|| {
        file.write_all(payload)?;
        drop(file);
        fs::rename(&temporary, target)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

pub(crate) fn compress_lz4(raw: &[u8]) -> Vec<u8> {
    lz4_flex::block::compress_prepend_size(raw)
}

pub(crate) fn decompress_lz4(compressed: &[u8], max_uncompressed: u64) -> Option<Vec<u8>> {
    let header: [u8; 4] = compressed.get(..4)?.try_into().ok()?;
    let body = &compressed[4..];
    let uncompressed_len = u32::from_le_bytes(header);
    let ratio_cap = (body.len() as u64).saturating_mul(256).saturating_add(256);
    if u64::from(uncompressed_len) > max_uncompressed.min(ratio_cap) {
        return None;
    }
    lz4_flex::block::decompress(body, uncompressed_len as usize).ok()
}

#[cfg(test)]
mod tests {
    use super::{compress_lz4, decompress_lz4};

    #[test]
    fn lz4_roundtrip_preserves_bytes() {
        let raw = b"pristine cache payload ".repeat(64);
        let compressed = compress_lz4(&raw);
        assert!(compressed.len() < raw.len());
        assert_eq!(decompress_lz4(&compressed, raw.len() as u64), Some(raw));
    }

    #[test]
    fn lz4_rejects_short_corrupt_and_oversized_headers() {
        assert_eq!(decompress_lz4(&[], 1024), None);
        assert_eq!(decompress_lz4(&[1, 2, 3], 1024), None);
        let raw = b"hello world hello world hello world";
        let compressed = compress_lz4(raw);
        assert_eq!(decompress_lz4(&compressed, raw.len() as u64 - 1), None);
        let mut forged = u32::MAX.to_le_bytes().to_vec();
        forged.extend_from_slice(&compressed[4..]);
        assert_eq!(decompress_lz4(&forged, 1024), None);
        let forged_gigabyte = [0x00, 0x00, 0x00, 0x40, 0x00];
        assert_eq!(decompress_lz4(&forged_gigabyte, 1024 * 1024 * 1024), None);
        assert_eq!(decompress_lz4(&compressed[..compressed.len() - 1], 1024), None);
    }
}
