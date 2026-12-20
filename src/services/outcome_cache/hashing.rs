use std::cell::RefCell;
use std::fs;
use std::io::Read;
use std::path::Path;

use crate::files::classification::BINARY_SNIFF_BYTES;

use super::entries::StatSignature;

const HASH_BUFFER_BYTES: usize = 65_536;

thread_local! {
    static READ_BUFFER: RefCell<Vec<u8>> = RefCell::new(vec![0u8; HASH_BUFFER_BYTES]);
}

fn read_head(file: &mut fs::File, head: &mut [u8]) -> Option<usize> {
    let mut filled = 0;
    while filled < head.len() {
        match file.read(&mut head[filled..]) {
            Ok(0) => break,
            Ok(count) => filled += count,
            Err(_) => return None,
        }
    }
    Some(filled)
}

fn finish_hash_with(file: &mut fs::File, hasher: &mut blake3::Hasher, buffer: &mut [u8]) -> Option<[u8; 32]> {
    loop {
        match file.read(buffer) {
            Ok(0) => return Some(hasher.finalize().into()),
            Ok(count) => {
                hasher.update(&buffer[..count]);
            }
            Err(_) => return None,
        }
    }
}

pub(super) fn hash_file(file: &mut fs::File) -> Option<[u8; 32]> {
    READ_BUFFER.with(|slot| {
        let mut buffer = slot.borrow_mut();
        let mut hasher = blake3::Hasher::new();
        finish_hash_with(file, &mut hasher, &mut buffer)
    })
}

fn finish_overflow_hash(file: &mut fs::File, expected: &[u8; 32], buffer: &mut [u8]) -> bool {
    let mut hasher = blake3::Hasher::new();
    hasher.update(buffer);
    finish_hash_with(file, &mut hasher, buffer).is_some_and(|digest| &digest == expected)
}

fn matches_small_file(file: &mut fs::File, expected: &[u8; 32], buffer: &mut [u8]) -> bool {
    let mut filled = 0usize;
    loop {
        let Ok(count) = file.read(&mut buffer[filled..]) else {
            return false;
        };
        if count == 0 {
            return blake3::hash(&buffer[..filled]).as_bytes() == expected;
        }
        filled += count;
        if filled == buffer.len() {
            return finish_overflow_hash(file, expected, buffer);
        }
    }
}

fn matches_full_hash(file: &mut fs::File, expected: &[u8; 32], expected_size: u64) -> bool {
    READ_BUFFER.with(|slot| {
        let mut buffer = slot.borrow_mut();
        if expected_size < buffer.len() as u64 {
            return matches_small_file(file, expected, &mut buffer);
        }
        let mut hasher = blake3::Hasher::new();
        finish_hash_with(file, &mut hasher, &mut buffer).is_some_and(|digest| &digest == expected)
    })
}

pub(super) fn matches_content_hash(location: &Path, expected: &[u8; 32], expected_size: u64, allow_head: bool) -> bool {
    let Ok(mut file) = fs::File::open(location) else {
        return false;
    };
    if !allow_head {
        return matches_full_hash(&mut file, expected, expected_size);
    }
    READ_BUFFER.with(|slot| {
        let mut buffer = slot.borrow_mut();
        let Some(filled) = read_head(&mut file, &mut buffer[..BINARY_SNIFF_BYTES]) else {
            return false;
        };
        let mut hasher = blake3::Hasher::new();
        hasher.update(&buffer[..filled]);
        if hasher.finalize().as_bytes() == expected {
            return true;
        }
        if filled < BINARY_SNIFF_BYTES {
            return false;
        }
        finish_hash_with(&mut file, &mut hasher, &mut buffer).is_some_and(|digest| &digest == expected)
    })
}

pub(super) fn hash_stat(hasher: &mut blake3::Hasher, signature: StatSignature) {
    hasher.update(&signature.dev.to_le_bytes());
    hasher.update(&signature.ino.to_le_bytes());
    hasher.update(&signature.size.to_le_bytes());
    hasher.update(&signature.mtime_ns.to_le_bytes());
    hasher.update(&signature.ctime_ns.to_le_bytes());
}
