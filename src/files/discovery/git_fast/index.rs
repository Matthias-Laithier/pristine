use std::fs;
use std::io::{ErrorKind, Read};
use std::path::Path;

use memchr::memchr;
use rustc_hash::FxHashSet;

const DIRC_MAGIC: &[u8; 4] = b"DIRC";
const HEADER_LEN: usize = 12;
const MAX_INDEX_BYTES: u64 = 64 * 1024 * 1024;
const MAX_INDEX_ENTRIES: usize = 500_000;
const BASE_ENTRY_LEN: usize = 62;
const EXTENDED_ENTRY_LEN: usize = 64;
const MODE_OFFSET: usize = 24;
const FLAGS_OFFSET: usize = 60;
const MODE_TYPE_MASK: u32 = 0o170000;
const GITLINK_MODE: u32 = 0o160000;
const STAGE_MASK: u16 = 0x3000;
const EXTENDED_FLAG: u16 = 0x4000;
const EXT_DISALLOWED_MASK: u16 = 0x6000;
const SPLIT_INDEX_EXT: &[u8; 4] = b"link";
const SHA1_LEN: usize = 20;
const SHA256_LEN: usize = 32;

fn read_be_u16(bytes: &[u8], offset: usize) -> Option<u16> {
    let slice = bytes.get(offset..offset + 2)?;
    Some(u16::from_be_bytes([slice[0], slice[1]]))
}

fn read_be_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    let slice = bytes.get(offset..offset + 4)?;
    Some(u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn parse_header(data: &[u8]) -> Option<(u32, usize)> {
    if data.get(0..4)? != DIRC_MAGIC {
        return None;
    }
    let version = read_be_u32(data, 4)?;
    if version != 2 && version != 3 {
        return None;
    }
    let count = usize::try_from(read_be_u32(data, 8)?).ok()?;
    (count <= MAX_INDEX_ENTRIES).then_some((version, count))
}

pub(super) struct IndexEntries {
    pub tracked: FxHashSet<String>,
    pub gitlinks: FxHashSet<String>,
}

fn entry_header_len(data: &[u8], offset: usize, version: u32) -> Option<(usize, bool)> {
    let mode = read_be_u32(data, offset + MODE_OFFSET)?;
    let is_gitlink = (mode & MODE_TYPE_MASK) == GITLINK_MODE;
    let flags = read_be_u16(data, offset + FLAGS_OFFSET)?;
    if (flags & STAGE_MASK) != 0 {
        return None;
    }
    if (flags & EXTENDED_FLAG) == 0 {
        return Some((BASE_ENTRY_LEN, is_gitlink));
    }
    if version != 3 {
        return None;
    }
    let extended = read_be_u16(data, offset + BASE_ENTRY_LEN)?;
    ((extended & EXT_DISALLOWED_MASK) == 0).then_some((EXTENDED_ENTRY_LEN, is_gitlink))
}

fn parse_entry(data: &[u8], offset: usize, version: u32) -> Option<(String, bool, usize)> {
    let (header_len, is_gitlink) = entry_header_len(data, offset, version)?;
    let name_start = offset + header_len;
    let remaining = data.get(name_start..)?;
    let name_len = memchr(0, remaining)?;
    let name = std::str::from_utf8(remaining.get(..name_len)?).ok()?;
    let entry_len = (header_len + name_len + 8) & !7;
    let next = offset.checked_add(entry_len)?;
    (next <= data.len()).then(|| (name.to_string(), is_gitlink, next))
}

fn next_extension_offset(data: &[u8], pos: usize, end: usize) -> Option<usize> {
    let sig = data.get(pos..pos + 4)?;
    if sig == SPLIT_INDEX_EXT || !sig.iter().all(u8::is_ascii_alphanumeric) {
        return None;
    }
    let size = usize::try_from(read_be_u32(data, pos + 4)?).ok()?;
    let next = pos.checked_add(8)?.checked_add(size)?;
    (next <= end).then_some(next)
}

fn has_valid_extensions(data: &[u8], start: usize, checksum_len: usize) -> bool {
    let Some(end) = data.len().checked_sub(checksum_len) else {
        return false;
    };
    if start > end {
        return false;
    }
    let mut pos = start;
    while pos < end {
        let Some(next) = next_extension_offset(data, pos, end) else {
            return false;
        };
        pos = next;
    }
    true
}

pub(super) fn parse_index_bytes(data: &[u8]) -> Option<IndexEntries> {
    let (version, count) = parse_header(data)?;
    let mut tracked = FxHashSet::with_capacity_and_hasher(count, Default::default());
    let mut gitlinks = FxHashSet::default();
    let mut offset = HEADER_LEN;
    for _ in 0..count {
        let (path, is_gitlink, next) = parse_entry(data, offset, version)?;
        if is_gitlink {
            gitlinks.insert(path);
        } else {
            tracked.insert(path);
        }
        offset = next;
    }
    let valid = has_valid_extensions(data, offset, SHA1_LEN) || has_valid_extensions(data, offset, SHA256_LEN);
    valid.then_some(IndexEntries { tracked, gitlinks })
}

pub(super) fn read_index_entries(git_dir: &Path) -> Option<IndexEntries> {
    let index_path = git_dir.join("index");
    let mut file = match fs::File::open(&index_path) {
        Ok(file) => file,
        Err(err) if err.kind() == ErrorKind::NotFound => {
            return Some(IndexEntries {
                tracked: FxHashSet::default(),
                gitlinks: FxHashSet::default(),
            });
        }
        Err(_) => return None,
    };
    let metadata = file.metadata().ok()?;
    if !metadata.is_file() || metadata.len() > MAX_INDEX_BYTES {
        return None;
    }
    let mut data = Vec::with_capacity(usize::try_from(metadata.len()).ok()?);
    file.read_to_end(&mut data).ok()?;
    parse_index_bytes(&data)
}
