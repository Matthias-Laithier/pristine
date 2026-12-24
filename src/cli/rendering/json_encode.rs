pub(crate) const FINDINGS_CHUNK_SIZE: usize = 1_024;

pub(crate) use super::json_escape::push_json_str;

pub(crate) struct JsonParts {
    pub(crate) header: Vec<u8>,
    pub(crate) finding_chunks: Vec<Vec<u8>>,
    pub(crate) footer: Vec<u8>,
}

impl JsonParts {
    pub(crate) fn into_bytes(self) -> Vec<u8> {
        if self.finding_chunks.is_empty() && self.footer.is_empty() {
            return self.header;
        }
        let chunks_len: usize = self.finding_chunks.iter().map(Vec::len).sum();
        let total = self.header.len() + chunks_len + self.footer.len();
        let mut out = Vec::with_capacity(total);
        out.extend_from_slice(&self.header);
        for chunk in &self.finding_chunks {
            out.extend_from_slice(chunk);
        }
        out.extend_from_slice(&self.footer);
        out
    }
}

#[inline]
pub(crate) fn push_usize(out: &mut Vec<u8>, mut value: usize) {
    if value == 0 {
        out.push(b'0');
        return;
    }
    let mut buf = [0u8; 20];
    let mut pos = buf.len();
    while value > 0 {
        pos -= 1;
        buf[pos] = b'0' + (value % 10) as u8;
        value /= 10;
    }
    out.extend_from_slice(&buf[pos..]);
}

#[inline]
pub(crate) fn push_str_field(out: &mut Vec<u8>, prefix: &[u8], value: &str) {
    out.extend_from_slice(prefix);
    push_json_str(out, value);
}

#[inline]
pub(crate) fn push_num_field(out: &mut Vec<u8>, prefix: &[u8], value: usize) {
    out.extend_from_slice(prefix);
    push_usize(out, value);
}

pub(crate) fn write_counts<'a, I: ExactSizeIterator<Item = (&'a str, usize)>>(
    out: &mut Vec<u8>,
    prefix: &[u8],
    entries: I,
    entry_indent: &[u8],
    close_indent: &[u8],
) {
    out.extend_from_slice(prefix);
    if entries.len() == 0 {
        out.extend_from_slice(b"{}");
        return;
    }
    out.extend_from_slice(b"{\n");
    for (idx, (key, count)) in entries.enumerate() {
        if idx > 0 {
            out.extend_from_slice(b",\n");
        }
        push_str_field(out, entry_indent, key);
        push_num_field(out, b": ", count);
    }
    out.push(b'\n');
    out.extend_from_slice(close_indent);
    out.push(b'}');
}

pub(crate) fn write_array<I: ExactSizeIterator, F: FnMut(&mut Vec<u8>, I::Item)>(
    out: &mut Vec<u8>,
    field: &[u8],
    items: I,
    mut render: F,
) {
    out.extend_from_slice(b"  \"");
    out.extend_from_slice(field);
    if items.len() == 0 {
        out.extend_from_slice(b"\": [],\n");
        return;
    }
    out.extend_from_slice(b"\": [\n");
    for (idx, item) in items.enumerate() {
        if idx > 0 {
            out.extend_from_slice(b",\n");
        }
        render(out, item);
    }
    out.extend_from_slice(b"\n  ],\n");
}

pub(crate) fn write_reason(out: &mut Vec<u8>, (path, reason): (&String, &String)) {
    push_str_field(out, b"    {\n      \"path\": ", path);
    push_str_field(out, b",\n      \"reason\": ", reason);
    out.extend_from_slice(b"\n    }");
}

pub(crate) fn write_str_item(out: &mut Vec<u8>, item: &str) {
    push_str_field(out, b"    ", item);
}

pub(crate) fn push_chunk_range(
    chunks: &mut Vec<Vec<(usize, usize)>>,
    current: &mut Vec<(usize, usize)>,
    current_len: &mut usize,
    (mut start, mut len): (usize, usize),
) {
    while len > 0 {
        let part = len.min(FINDINGS_CHUNK_SIZE - *current_len);
        current.push((start, part));
        start += part;
        len -= part;
        *current_len += part;
        if *current_len == FINDINGS_CHUNK_SIZE {
            chunks.push(std::mem::take(current));
            *current_len = 0;
        }
    }
}
