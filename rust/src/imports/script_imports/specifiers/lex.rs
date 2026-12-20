use std::sync::LazyLock;

use memchr::memmem;
use regex::Regex;

static UNICODE_WORD_CHAR: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"^\w").ok());

#[inline]
fn utf8_char_len(first: u8) -> usize {
    if first < 0x80 {
        1
    } else if first < 0xE0 {
        2
    } else if first < 0xF0 {
        3
    } else {
        4
    }
}

#[inline]
fn is_ascii_ws(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c)
}

#[inline]
fn ws_char_len(text: &str, pos: usize) -> usize {
    let byte = text.as_bytes()[pos];
    if byte < 0x80 {
        return usize::from(is_ascii_ws(byte));
    }
    text[pos..]
        .chars()
        .next()
        .filter(|ch| ch.is_whitespace())
        .map_or(0, char::len_utf8)
}

#[inline]
pub(super) fn skip_ws(text: &str, mut pos: usize) -> usize {
    let len = text.len();
    while pos < len {
        let step = ws_char_len(text, pos);
        if step == 0 {
            break;
        }
        pos += step;
    }
    pos
}

#[inline]
fn is_ident_start(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || matches!(byte, b'_' | b'$')
}

#[inline]
fn unicode_word_len(slice: &str) -> usize {
    UNICODE_WORD_CHAR
        .as_ref()
        .and_then(|regex| regex.find(slice))
        .map_or(0, |found| found.end())
}

#[inline]
fn ident_continue_len(text: &str, pos: usize) -> usize {
    let byte = text.as_bytes()[pos];
    if byte < 0x80 {
        return usize::from(byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'$'));
    }
    unicode_word_len(&text[pos..])
}

#[inline]
pub(super) fn is_word_byte_before(text: &str, pos: usize) -> bool {
    if pos == 0 {
        return false;
    }
    let prev = text.as_bytes()[pos - 1];
    if prev < 0x80 {
        return prev.is_ascii_alphanumeric() || prev == b'_';
    }
    let Some(ch) = text[..pos].chars().next_back() else {
        return false;
    };
    unicode_word_len(&text[pos - ch.len_utf8()..pos]) > 0
}

#[inline]
pub(super) fn is_word_byte_at(text: &str, pos: usize) -> bool {
    let Some(&byte) = text.as_bytes().get(pos) else {
        return false;
    };
    if byte < 0x80 {
        return byte.is_ascii_alphanumeric() || byte == b'_';
    }
    unicode_word_len(&text[pos..]) > 0
}

pub(super) fn skip_ident(text: &str, pos: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    if !bytes.get(pos).copied().is_some_and(is_ident_start) {
        return None;
    }
    let mut cursor = pos + 1;
    while cursor < bytes.len() {
        let step = ident_continue_len(text, cursor);
        if step == 0 {
            break;
        }
        cursor += step;
    }
    Some(cursor)
}

#[inline]
fn next_after_escape(bytes: &[u8], backslash: usize) -> Option<usize> {
    let next = backslash + 1;
    (next < bytes.len()).then(|| next + utf8_char_len(bytes[next]))
}

pub(super) fn skip_quoted(bytes: &[u8], pos: usize, quote: u8) -> Result<usize, usize> {
    let mut cursor = pos + 1;
    while cursor < bytes.len() {
        let Some(rel) = memchr::memchr3(quote, b'\\', b'\n', &bytes[cursor..]) else {
            return Err(bytes.len());
        };
        cursor += rel;
        if bytes[cursor] == quote {
            return Ok(cursor + 1);
        }
        if bytes[cursor] == b'\n' {
            return Err(cursor);
        }
        let Some(next) = next_after_escape(bytes, cursor) else {
            return Err(bytes.len());
        };
        cursor = next;
    }
    Err(bytes.len())
}

pub(super) fn skip_backtick(bytes: &[u8], pos: usize) -> Option<usize> {
    let mut cursor = pos + 1;
    while cursor < bytes.len() {
        cursor += memchr::memchr2(b'`', b'\\', &bytes[cursor..])?;
        if bytes[cursor] == b'`' {
            return Some(cursor + 1);
        }
        cursor = next_after_escape(bytes, cursor)?;
    }
    None
}

pub(super) fn skip_line_comment(bytes: &[u8], pos: usize) -> usize {
    memchr::memchr(b'\n', &bytes[pos + 2..]).map_or(bytes.len(), |rel| pos + 2 + rel)
}

pub(super) fn skip_block_comment(bytes: &[u8], pos: usize) -> Option<usize> {
    memmem::find(&bytes[pos + 2..], b"*/").map(|rel| pos + 2 + rel + 2)
}

pub(super) fn parse_specifier(text: &str, pos: usize) -> Option<(&str, usize)> {
    let bytes = text.as_bytes();
    let quote = *bytes.get(pos)?;
    if !matches!(quote, b'\'' | b'"' | b'`') {
        return None;
    }
    let start = pos + 1;
    let mut cursor = start;
    while cursor < bytes.len() {
        let byte = bytes[cursor];
        if byte == quote {
            return (cursor > start).then_some((&text[start..cursor], cursor + 1));
        }
        if matches!(byte, b'\'' | b'"' | b'`' | b'\n') {
            return None;
        }
        cursor += 1;
    }
    None
}
