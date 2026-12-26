const HEX: &[u8; 16] = b"0123456789abcdef";

const NEEDS_ESCAPE: [bool; 256] = {
    let mut table = [false; 256];
    let mut byte = 0;
    while byte < 0x20 {
        table[byte] = true;
        byte += 1;
    }
    table[b'"' as usize] = true;
    table[b'\\' as usize] = true;
    table
};

#[inline]
fn find_escape(bytes: &[u8]) -> Option<usize> {
    bytes.iter().position(|&byte| NEEDS_ESCAPE[byte as usize])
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
