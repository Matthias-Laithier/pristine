pub(super) fn skip_quoted_string(source: &str, start: usize) -> usize {
    let bytes = source.as_bytes();
    let mut pos = start + 1;
    while let Some(&byte) = bytes.get(pos) {
        if byte == b'\\' {
            pos = (pos + 2).min(bytes.len());
            continue;
        }
        pos += 1;
        if byte == b'"' {
            break;
        }
    }
    pos
}

pub(super) fn raw_string_header(rest: &str) -> Option<(usize, usize)> {
    let prefix = if rest.starts_with("br") || rest.starts_with("cr") {
        2
    } else if rest.starts_with('r') {
        1
    } else {
        return None;
    };
    let tail = rest.as_bytes().get(prefix..)?;
    let hashes = tail.iter().take_while(|byte| **byte == b'#').count();
    (*tail.get(hashes)? == b'"').then_some((prefix + hashes + 1, hashes))
}

pub(super) fn skip_raw_string(source: &str, mut pos: usize, hashes: usize) -> usize {
    let bytes = source.as_bytes();
    while pos < bytes.len() {
        if bytes[pos] == b'"' && trailing_hashes(bytes, pos + 1, hashes) {
            return pos + 1 + hashes;
        }
        pos += 1;
    }
    pos
}

fn skip_escaped_char_literal(rest: &str, prefix: usize) -> Option<usize> {
    let mut pos = prefix + 2;
    let bytes = rest.as_bytes();
    while let Some(&byte) = bytes.get(pos) {
        pos += 1;
        if byte == b'\'' {
            return Some(pos);
        }
    }
    (prefix == 2).then_some(rest.len())
}

pub(super) fn skip_char_literal(rest: &str) -> Option<usize> {
    let prefix = if rest.starts_with("b'") {
        2
    } else if rest.starts_with('\'') {
        1
    } else {
        return None;
    };
    let tail = rest.get(prefix..)?;
    if tail.starts_with('\\') {
        return skip_escaped_char_literal(rest, prefix);
    }
    let ch = tail.chars().next()?;
    let after = prefix + ch.len_utf8();
    (rest.as_bytes().get(after) == Some(&b'\'')).then_some(after + 1)
}

fn trailing_hashes(bytes: &[u8], start: usize, count: usize) -> bool {
    bytes
        .get(start..start + count)
        .is_some_and(|slice| slice.iter().all(|byte| *byte == b'#'))
}
