const INDEX_SIGNATURE: [u8; 4] = *b"DIRC";
const INDEX_HEADER_BYTES: usize = 12;
const INDEX_ENTRY_BYTES: usize = 62;
const INDEX_EXTENDED_FLAG: u16 = 0x4000;
const INDEX_ALIGNMENT: usize = 8;
const INDEX_EXTENSION_HEADER_BYTES: usize = 8;
const INDEX_TRAILER_BYTES: usize = 20;
const MIN_INDEX_VERSION: u32 = 2;
const MAX_INDEX_VERSION: u32 = 4;

struct IndexReader<'a> {
    bytes: &'a [u8],
    version: u32,
    cursor: usize,
    previous: String,
}

impl<'a> IndexReader<'a> {
    fn new(bytes: &'a [u8], version: u32) -> Self {
        Self {
            bytes,
            version,
            cursor: INDEX_HEADER_BYTES,
            previous: String::new(),
        }
    }

    fn entry(&mut self) -> Option<String> {
        let start = self.cursor;
        let flags = self.entry_flags()?;
        if flags & INDEX_EXTENDED_FLAG != 0 {
            if self.version < 3 {
                return None;
            }
            self.cursor += 2;
        }
        if self.version == MAX_INDEX_VERSION {
            self.read_compressed()?;
        } else {
            self.read_plain(start)?;
        }
        Some(self.previous.clone())
    }

    fn entry_flags(&mut self) -> Option<u16> {
        let end = self.cursor.checked_add(INDEX_ENTRY_BYTES)?;
        let header = self.bytes.get(self.cursor..end)?;
        self.cursor = end;
        Some(u16::from_be_bytes([header[60], header[61]]))
    }

    fn terminated(&self) -> Option<usize> {
        let tail = self.bytes.get(self.cursor..)?;
        Some(self.cursor + tail.iter().position(|byte| *byte == 0)?)
    }

    fn read_plain(&mut self, start: usize) -> Option<()> {
        let end = self.terminated()?;
        self.previous = String::from_utf8(self.bytes.get(self.cursor..end)?.to_vec()).ok()?;
        self.cursor = end + 1;
        self.cursor = start + (self.cursor - start).div_ceil(INDEX_ALIGNMENT) * INDEX_ALIGNMENT;
        Some(())
    }

    fn read_compressed(&mut self) -> Option<()> {
        let (stripped, next) = read_offset_varint(self.bytes, self.cursor)?;
        self.cursor = next;
        let end = self.terminated()?;
        if stripped > self.previous.len() {
            return None;
        }
        let keep = self.previous.len() - stripped;
        let mut joined = Vec::with_capacity(keep + end - self.cursor);
        joined.extend_from_slice(&self.previous.as_bytes()[..keep]);
        joined.extend_from_slice(self.bytes.get(self.cursor..end)?);
        self.previous = String::from_utf8(joined).ok()?;
        self.cursor = end + 1;
        Some(())
    }

    fn finish(self, paths: Vec<String>) -> Option<Vec<String>> {
        let mut cursor = self.cursor;
        let end = self.bytes.len().checked_sub(INDEX_TRAILER_BYTES)?;
        while cursor + INDEX_EXTENSION_HEADER_BYTES <= end {
            let signature = self.bytes.get(cursor..cursor + 4)?;
            let size = u32::from_be_bytes(self.bytes.get(cursor + 4..cursor + 8)?.try_into().ok()?);
            cursor += INDEX_EXTENSION_HEADER_BYTES;
            if signature[0].is_ascii_lowercase() {
                return None;
            }
            cursor += size as usize;
        }
        (cursor == end).then_some(paths)
    }
}

fn index_header(bytes: &[u8]) -> Option<(u32, usize)> {
    if bytes.len() < INDEX_HEADER_BYTES || bytes[..INDEX_SIGNATURE.len()] != INDEX_SIGNATURE {
        return None;
    }
    let version = u32::from_be_bytes(bytes.get(4..8)?.try_into().ok()?);
    if !(MIN_INDEX_VERSION..=MAX_INDEX_VERSION).contains(&version) {
        return None;
    }
    let count = u32::from_be_bytes(bytes.get(8..INDEX_HEADER_BYTES)?.try_into().ok()?) as usize;
    Some((version, count))
}

pub fn parse_index(bytes: &[u8]) -> Option<Vec<String>> {
    let (version, count) = index_header(bytes)?;
    let mut reader = IndexReader::new(bytes, version);
    let mut paths: Vec<String> = Vec::with_capacity(count);
    for _ in 0..count {
        paths.push(reader.entry()?);
    }
    reader.finish(paths)
}

fn read_offset_varint(bytes: &[u8], start: usize) -> Option<(usize, usize)> {
    let mut byte = *bytes.get(start)?;
    let mut cursor = start + 1;
    let mut value = usize::from(byte & 0x7f);
    while byte & 0x80 != 0 {
        byte = *bytes.get(cursor)?;
        cursor += 1;
        value = value.checked_add(1)?.checked_mul(128)? + usize::from(byte & 0x7f);
    }
    Some((value, cursor))
}

#[cfg(test)]
#[path = "decode_tests.rs"]
mod tests;
