fn decode_hex(text: &str, start: usize, count: usize) -> Option<(u32, usize)> {
    let slice = text.get(start..start.checked_add(count)?)?;
    let value = u32::from_str_radix(slice, 16).ok()?;
    Some((value, start + count))
}

fn decode_unicode_escape(text: &str, start: usize) -> Option<(char, usize)> {
    let rest = text.get(start..)?.strip_prefix('{')?;
    let close = rest.find('}')?;
    let digits = &rest[..close];
    if digits.is_empty() || digits.len() > 6 {
        return None;
    }
    let code = u32::from_str_radix(digits, 16).ok()?;
    Some((char::from_u32(code)?, start + 1 + close + 1))
}

fn simple_rust_escape(byte: u8) -> Option<char> {
    match byte {
        b'\\' => Some('\\'),
        b'"' => Some('"'),
        b'\'' => Some('\''),
        b'n' => Some('\n'),
        b'r' => Some('\r'),
        b't' => Some('\t'),
        b'0' => Some('\0'),
        _ => None,
    }
}

fn decode_escape(text: &str, cursor: usize, out: &mut String) -> Option<usize> {
    let byte = *text.as_bytes().get(cursor)?;
    let next = cursor + 1;
    if let Some(ch) = simple_rust_escape(byte) {
        out.push(ch);
        return Some(next);
    }
    match byte {
        b'\n' | b'\r' => {
            let trimmed = text[next..].trim_start_matches([' ', '\t', '\n', '\r']);
            Some(text.len() - trimmed.len())
        }
        b'x' => {
            let (value, end) = decode_hex(text, next, 2)?;
            out.push(char::from(u8::try_from(value).ok()?));
            Some(end)
        }
        b'u' => {
            let (ch, end) = decode_unicode_escape(text, next)?;
            out.push(ch);
            Some(end)
        }
        _ => None,
    }
}

fn unescape_quoted(body: &str) -> Option<String> {
    let mut out = String::with_capacity(body.len());
    let mut cursor = 0usize;
    while cursor < body.len() {
        let ch = body[cursor..].chars().next()?;
        if ch == '\\' {
            cursor = decode_escape(body, cursor + 1, &mut out)?;
        } else {
            out.push(ch);
            cursor += ch.len_utf8();
        }
    }
    Some(out)
}

fn decode_raw_string(raw: &str) -> Option<String> {
    let rest = raw.strip_prefix('b').unwrap_or(raw).strip_prefix('r')?;
    let hashes = rest.bytes().take_while(|byte| *byte == b'#').count();
    let after_open = rest.get(hashes..)?.strip_prefix('"')?;
    let close_len = 1 + hashes;
    if after_open.len() < close_len {
        return None;
    }
    let split = after_open.len() - close_len;
    let suffix = &after_open[split..];
    let valid_close = suffix.starts_with('"') && suffix[1..].bytes().all(|byte| byte == b'#');
    valid_close.then(|| after_open[..split].to_string())
}

pub(super) fn decode_rust_literal(kind: &str, raw: &str) -> Option<String> {
    match kind {
        "raw_string_literal" => decode_raw_string(raw),
        "string_literal" => {
            let body = raw
                .strip_prefix('b')
                .unwrap_or(raw)
                .strip_prefix('"')?
                .strip_suffix('"')?;
            unescape_quoted(body)
        }
        "char_literal" => {
            let body = raw
                .strip_prefix('b')
                .unwrap_or(raw)
                .strip_prefix('\'')?
                .strip_suffix('\'')?;
            unescape_quoted(body)
        }
        _ => None,
    }
}
