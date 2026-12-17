//! Stable read digests used by the outcome cache.
//!
//! Port of `pristine/files/read_digests.py`. Digests describe what was read so
//! a cached outcome can be validated: file contents, directory listings,
//! symlink targets, and metadata signatures.

use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::Path;

use sha2::{Digest, Sha256};

use crate::files::paths::FileStat;
use crate::reports::outcomes::{FileRead, FileSignature};

pub const ABSENT: &str = "absent";
pub const UNREADABLE: &str = "unreadable";

const HASH_CHUNK_BYTES: usize = 64 * 1024;

/// `read_digests.signature_of`.
pub fn signature_of(metadata: &fs::Metadata) -> FileSignature {
    FileStat::from_metadata(metadata).signature()
}

pub fn signature_of_stat(stat: &FileStat) -> FileSignature {
    stat.signature()
}

/// `read_digests.file_signature`: follows symlinks.
pub fn file_signature(path: impl AsRef<Path>) -> Option<FileSignature> {
    fs::metadata(path).ok().map(|metadata| signature_of(&metadata))
}

/// `read_digests.link_signature`: does not follow symlinks.
pub fn link_signature(path: impl AsRef<Path>) -> Option<FileSignature> {
    fs::symlink_metadata(path).ok().map(|metadata| signature_of(&metadata))
}

fn sha256_hex(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;

    let mut encoded = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(encoded, "{byte:02x}");
    }
    encoded
}

fn os_name_bytes(name: &OsStr) -> Vec<u8> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;

        name.as_bytes().to_vec()
    }
    #[cfg(not(unix))]
    {
        name.to_string_lossy().into_owned().into_bytes()
    }
}

/// `read_digests.listing_digest`: sorted names joined by NUL, then hashed.
pub fn listing_digest(path: impl AsRef<Path>) -> io::Result<String> {
    let mut names: Vec<Vec<u8>> = Vec::new();
    for entry in fs::read_dir(path)? {
        names.push(os_name_bytes(&entry?.file_name()));
    }
    names.sort();
    let mut joined = Vec::new();
    for (index, name) in names.iter().enumerate() {
        if index > 0 {
            joined.push(0);
        }
        joined.extend_from_slice(name);
    }
    Ok(sha256_hex(&joined))
}

/// `read_digests.target_digest`.
pub fn target_digest(path: impl AsRef<Path>, metadata: &FileStat, listed: bool) -> io::Result<String> {
    let path = path.as_ref();
    if metadata.is_file() {
        let mut source = File::open(path)?;
        let mut hasher = Sha256::new();
        let mut buffer = [0u8; HASH_CHUNK_BYTES];
        loop {
            let read = source.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            hasher.update(&buffer[..read]);
        }
        return Ok(format!("file:{}", hex(&hasher.finalize())));
    }
    if metadata.is_dir() {
        return if listed {
            Ok(format!("directory:{}", listing_digest(path)?))
        } else {
            Ok("directory".to_string())
        };
    }
    Ok("other".to_string())
}

fn absent_error(error: &io::Error) -> bool {
    matches!(error.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory)
}

fn failure(error: &io::Error) -> String {
    if absent_error(error) {
        ABSENT.to_string()
    } else {
        UNREADABLE.to_string()
    }
}

/// `read_digests.read_digest`.
pub fn read_digest(path: impl AsRef<Path>, listed: bool) -> String {
    let path = path.as_ref();
    let link = match fs::symlink_metadata(path) {
        Ok(metadata) => FileStat::from_metadata(&metadata),
        Err(error) => return failure(&error),
    };
    if link.is_symlink() {
        let target = match fs::read_link(path) {
            Ok(target) => target,
            Err(error) => return failure(&error),
        };
        let stat = match fs::metadata(path) {
            Ok(metadata) => FileStat::from_metadata(&metadata),
            Err(error) => return failure(&error),
        };
        return match target_digest(path, &stat, listed) {
            Ok(digest) => format!("link:{}|{digest}", target.to_string_lossy()),
            Err(error) => failure(&error),
        };
    }
    match target_digest(path, &link, listed) {
        Ok(digest) => digest,
        Err(error) => failure(&error),
    }
}

/// `read_digests.observed_read`.
pub fn observed_read(path: impl AsRef<Path>, listed: bool, signature: Option<FileSignature>) -> FileRead {
    FileRead {
        listed,
        digest: read_digest(path, listed),
        signature,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::test_support::TempDir;

    #[test]
    fn listing_digest_is_order_independent_and_sorted() {
        let temp = TempDir::new("listing");
        temp.write("b.py", "");
        temp.write("a.py", "");
        temp.write("c.py", "");
        let expected = sha256_hex(b"a.py\0b.py\0c.py");
        assert_eq!(listing_digest(temp.path()).unwrap(), expected);
    }

    #[test]
    fn target_digests_describe_files_directories_and_others() {
        let temp = TempDir::new("target-digest");
        temp.write("file.py", "value = 1\n");
        let file = temp.path().join("file.py");
        let stat = crate::files::paths::lstat(&file).unwrap();
        let digest = target_digest(&file, &stat, false).unwrap();
        assert_eq!(digest, format!("file:{}", sha256_hex(b"value = 1\n")));

        let directory = crate::files::paths::lstat(temp.path()).unwrap();
        assert_eq!(target_digest(temp.path(), &directory, false).unwrap(), "directory");
        assert!(
            target_digest(temp.path(), &directory, true)
                .unwrap()
                .starts_with("directory:")
        );
    }

    #[test]
    fn read_digest_handles_files_symlinks_and_missing_paths() {
        let temp = TempDir::new("read-digest");
        temp.write("file.py", "value = 1\n");
        temp.symlink("link.py", temp.path().join("file.py"));
        temp.symlink("broken.py", temp.path().join("missing.py"));

        let file = temp.path().join("file.py");
        let expected_file = format!("file:{}", sha256_hex(b"value = 1\n"));
        assert_eq!(read_digest(&file, false), expected_file);

        let link = temp.path().join("link.py");
        assert_eq!(
            read_digest(&link, false),
            format!("link:{}|{expected_file}", temp.path().join("file.py").to_string_lossy())
        );

        assert_eq!(read_digest(temp.path().join("missing.py"), false), ABSENT);
        assert_eq!(read_digest(temp.path().join("broken.py"), false), ABSENT);
    }

    #[test]
    fn observed_read_carries_the_signature() {
        let temp = TempDir::new("observed-read");
        temp.write("file.py", "value = 1\n");
        let file = temp.path().join("file.py");
        let signature = file_signature(&file).expect("signature");
        let read = observed_read(&file, false, Some(signature));
        assert!(!read.listed);
        assert!(read.digest.starts_with("file:"));
        assert_eq!(read.signature, Some(signature));
        assert_eq!(
            link_signature(&file).expect("link signature"),
            signature_of(&fs::symlink_metadata(&file).unwrap())
        );
    }
}
