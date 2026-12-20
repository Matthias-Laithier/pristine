use std::borrow::Cow;

#[inline]
fn utf8_char_len(first: u8) -> usize {
    match first {
        ..0x80 => 1,
        0x80..0xE0 => 2,
        0xE0..0xF0 => 3,
        _ => 4,
    }
}

fn template_step(bytes: &[u8], index: usize, depth: &mut usize) -> (usize, Option<u8>) {
    let character = bytes[index];
    if *depth == 0 && bytes.get(index..index + 2) == Some(b"${") {
        *depth = 1;
        return (index + 2, Some(b' '));
    }
    if *depth == 0 && character == b'\\' {
        return (index + 2, None);
    }
    if *depth > 0 {
        match character {
            b'{' => *depth += 1,
            b'}' => *depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    let output = if *depth > 0 || character == b'\n' {
        character
    } else {
        b' '
    };
    (index + 1, Some(output))
}

fn push_stripped_template(raw: &[u8], out: &mut String, scratch: &mut Vec<u8>) {
    scratch.clear();
    let mut depth = 0usize;
    let mut index = 1;
    let limit = raw.len().saturating_sub(1);
    while index < limit {
        let (next, byte) = template_step(raw, index, &mut depth);
        if let Some(byte) = byte {
            scratch.push(byte);
        }
        index = next;
    }
    match std::str::from_utf8(scratch) {
        Ok(valid) => out.push_str(valid),
        Err(_) => out.push_str(&String::from_utf8_lossy(scratch)),
    }
}

fn step_escape(bytes: &[u8], index: usize, newlines: &mut usize) -> Option<usize> {
    let next = index + 1;
    let &escaped = bytes.get(next)?;
    if escaped == b'\n' {
        *newlines += 1;
        Some(next + 1)
    } else {
        Some(next + utf8_char_len(escaped))
    }
}

fn scan_quoted(bytes: &[u8], start: usize, quote: u8, fail_limit: &mut usize) -> Option<(usize, usize)> {
    if start < *fail_limit {
        return None;
    }
    let mut index = start + 1;
    let mut newlines = 0usize;
    while index < bytes.len() {
        let byte = bytes[index];
        if byte == b'\\' {
            let Some(next) = step_escape(bytes, index, &mut newlines) else {
                *fail_limit = bytes.len();
                return None;
            };
            index = next;
        } else if byte == b'\n' {
            *fail_limit = index;
            return None;
        } else if byte == quote {
            return Some((index + 1, newlines));
        } else {
            index += 1;
        }
    }
    *fail_limit = bytes.len();
    None
}

fn scan_template(bytes: &[u8], start: usize, fail_limit: &mut usize) -> Option<usize> {
    if start < *fail_limit {
        return None;
    }
    let mut index = start + 1;
    let mut ignored = 0usize;
    while index < bytes.len() {
        let byte = bytes[index];
        if byte == b'\\' {
            let Some(next) = step_escape(bytes, index, &mut ignored) else {
                *fail_limit = bytes.len();
                return None;
            };
            index = next;
        } else if byte == b'`' {
            return Some(index + 1);
        } else {
            index += 1;
        }
    }
    *fail_limit = bytes.len();
    None
}

fn scan_block_comment(bytes: &[u8], start: usize, fail_limit: &mut usize) -> Option<(usize, usize)> {
    if start < *fail_limit {
        return None;
    }
    let mut index = start + 2;
    let mut newlines = 0usize;
    while index + 1 < bytes.len() {
        if bytes[index] == b'*' && bytes[index + 1] == b'/' {
            return Some((index + 2, newlines));
        }
        if bytes[index] == b'\n' {
            newlines += 1;
        }
        index += 1;
    }
    *fail_limit = bytes.len();
    None
}

#[derive(Default)]
struct FailLimits {
    sq: usize,
    dq: usize,
    bt: usize,
    bc: usize,
}

enum Noise {
    Blank(usize, usize),
    Template(usize),
}

fn next_noise(bytes: &[u8], index: usize, limits: &mut FailLimits) -> Option<Noise> {
    match bytes[index] {
        b'/' if bytes.get(index + 1) == Some(&b'/') => {
            let end = memchr::memchr(b'\n', &bytes[index + 2..]).map_or(bytes.len(), |off| index + 2 + off);
            Some(Noise::Blank(end, 0))
        }
        b'/' if bytes.get(index + 1) == Some(&b'*') => {
            scan_block_comment(bytes, index, &mut limits.bc).map(|(end, nl)| Noise::Blank(end, nl))
        }
        b'\'' => scan_quoted(bytes, index, b'\'', &mut limits.sq).map(|(end, nl)| Noise::Blank(end, nl)),
        b'"' => scan_quoted(bytes, index, b'"', &mut limits.dq).map(|(end, nl)| Noise::Blank(end, nl)),
        b'`' => scan_template(bytes, index, &mut limits.bt).map(Noise::Template),
        _ => None,
    }
}

fn apply_noise(noise: Noise, bytes: &[u8], start: usize, buf: &mut String, scratch: &mut Vec<u8>) -> usize {
    match noise {
        Noise::Blank(end, newlines) => {
            buf.extend(std::iter::repeat_n('\n', newlines));
            end
        }
        Noise::Template(end) => {
            push_stripped_template(&bytes[start..end], buf, scratch);
            end
        }
    }
}

pub(super) fn clean_script(text: &str) -> Cow<'_, str> {
    let bytes = text.as_bytes();
    let mut out: Option<String> = None;
    let mut scratch = Vec::new();
    let mut limits = FailLimits::default();
    let mut copied = 0usize;
    let mut index = 0usize;
    while index < bytes.len() {
        let Some(noise) = next_noise(bytes, index, &mut limits) else {
            index += 1;
            continue;
        };
        let buf = out.get_or_insert_with(|| String::with_capacity(text.len()));
        buf.push_str(&text[copied..index]);
        let end = apply_noise(noise, bytes, index, buf, &mut scratch);
        copied = end;
        index = end;
    }
    out.map_or(Cow::Borrowed(text), |mut buf| {
        buf.push_str(&text[copied..]);
        Cow::Owned(buf)
    })
}
