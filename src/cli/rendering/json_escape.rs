const HEX: &[u8; 16] = b"0123456789abcdef";

#[inline]
fn needs_escape(byte: u8) -> bool {
    byte < 0x20 || byte == b'"' || byte == b'\\'
}

#[inline]
fn chunk_has_escape(chunk: &[u8; 8]) -> bool {
    const LO: u64 = 0x0101_0101_0101_0101;
    const HI: u64 = 0x8080_8080_8080_8080;
    let word = u64::from_ne_bytes(*chunk);
    let q = word ^ (LO * u64::from(b'"'));
    let s = word ^ (LO * u64::from(b'\\'));
    let hit =
        (word.wrapping_sub(LO * 0x20) & !word & HI) | (q.wrapping_sub(LO) & !q & HI) | (s.wrapping_sub(LO) & !s & HI);
    hit != 0
}

#[inline]
fn find_escape(bytes: &[u8]) -> Option<usize> {
    let (chunks, remainder) = bytes.as_chunks::<8>();
    for (idx, chunk) in chunks.iter().enumerate() {
        if !chunk_has_escape(chunk) {
            continue;
        }
        return chunk.iter().position(|&b| needs_escape(b)).map(|i| idx * 8 + i);
    }
    remainder
        .iter()
        .position(|&b| needs_escape(b))
        .map(|i| chunks.len() * 8 + i)
}

fn push_escaped_byte(out: &mut Vec<u8>, byte: u8) {
    let escaped: &[u8] = match byte {
        b'"' => b"\\\"",
        b'\\' => b"\\\\",
        0x08 => b"\\b",
        0x0c => b"\\f",
        b'\n' => b"\\n",
        b'\r' => b"\\r",
        b'\t' => b"\\t",
        other => {
            return out.extend_from_slice(&[
                b'\\',
                b'u',
                b'0',
                b'0',
                HEX[(other >> 4) as usize],
                HEX[(other & 0x0f) as usize],
            ]);
        }
    };
    out.extend_from_slice(escaped);
}

#[inline]
pub(crate) fn push_json_str(out: &mut Vec<u8>, value: &str) {
    let bytes = value.as_bytes();
    out.push(b'"');
    let Some(first) = find_escape(bytes) else {
        out.extend_from_slice(bytes);
        out.push(b'"');
        return;
    };
    push_json_escaped(out, bytes, first);
    out.push(b'"');
}

#[cold]
fn push_json_escaped(out: &mut Vec<u8>, bytes: &[u8], first: usize) {
    let mut start = 0;
    let mut hit = first;
    loop {
        out.extend_from_slice(&bytes[start..hit]);
        push_escaped_byte(out, bytes[hit]);
        start = hit + 1;
        let Some(next) = find_escape(&bytes[start..]) else {
            return out.extend_from_slice(&bytes[start..]);
        };
        hit = start + next;
    }
}
