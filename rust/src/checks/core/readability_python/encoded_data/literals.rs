pub(super) struct Literal {
    value: Vec<u8>,
    bytes: bool,
}

impl Literal {
    fn new(bytes: bool) -> Self {
        Self {
            value: Vec::new(),
            bytes,
        }
    }

    fn push(&mut self, character: char) -> Option<()> {
        if self.bytes && !character.is_ascii() {
            return None;
        }
        let mut encoded = [0; 4];
        self.value
            .extend_from_slice(character.encode_utf8(&mut encoded).as_bytes());
        Some(())
    }

    fn push_codepoint(&mut self, codepoint: u32) -> Option<()> {
        self.push(char::from_u32(codepoint)?)
    }
}

fn hex(text: &str, start: usize, count: usize) -> Option<(u32, usize)> {
    let mut value = 0u32;
    for &byte in text.as_bytes().get(start..start.checked_add(count)?)? {
        value = value.checked_mul(16)?.checked_add(char::from(byte).to_digit(16)?)?;
    }
    Some((value, start + count))
}

fn simple_escape(escape: u8) -> Option<char> {
    match escape {
        b'\\' | b'\'' | b'"' => Some(char::from(escape)),
        b'a' => Some('\x07'),
        b'b' => Some('\x08'),
        b'f' => Some('\x0c'),
        b'n' => Some('\n'),
        b'r' => Some('\r'),
        b't' => Some('\t'),
        b'v' => Some('\x0b'),
        _ => None,
    }
}

fn hex_byte(text: &str, next: usize, part: &mut Literal) -> Option<usize> {
    let (value, end) = hex(text, next, 2)?;
    if part.bytes {
        part.value.push(value as u8);
    } else {
        part.push(char::from(value as u8))?;
    }
    Some(end)
}

fn octal(bytes: &[u8], cursor: usize, first: u8, part: &mut Literal) -> Option<usize> {
    let mut value = u32::from(first - b'0');
    let mut end = cursor;
    while end < cursor + 2 {
        let Some(&digit) = bytes.get(end).filter(|digit| (b'0'..=b'7').contains(digit)) else {
            break;
        };
        value = value * 8 + u32::from(digit - b'0');
        end += 1;
    }
    if part.bytes {
        part.value.push(value as u8);
    } else {
        part.push_codepoint(value)?;
    }
    Some(end)
}

fn escape(text: &str, cursor: usize, part: &mut Literal) -> Option<usize> {
    let bytes = text.as_bytes();
    let escaped = *bytes.get(cursor)?;
    let next = cursor + 1;
    if let Some(character) = simple_escape(escaped) {
        part.push(character)?;
        return Some(next);
    }
    match escaped {
        b'\n' => Some(next),
        b'\r' => Some(next + usize::from(bytes.get(next) == Some(&b'\n'))),
        b'0'..=b'7' => octal(bytes, next, escaped, part),
        b'x' => hex_byte(text, next, part),
        b'u' | b'U' if !part.bytes => {
            let (value, end) = hex(text, next, if escaped == b'u' { 4 } else { 8 })?;
            part.push_codepoint(value)?;
            Some(end)
        }
        _ => {
            part.push('\\')?;
            let character = text.get(cursor..)?.chars().next()?;
            part.push(character)?;
            Some(cursor + character.len_utf8())
        }
    }
}

fn prefix(text: &str, start: usize) -> Option<(usize, usize, bool, bool, bool)> {
    let bytes = text.as_bytes();
    let quote = (start..bytes.len()).find(|&index| !bytes[index].is_ascii_alphabetic())?;
    let lower = text[start..quote].to_ascii_lowercase();
    let known = lower.len() <= 2 && matches!(lower.as_str(), "" | "r" | "u" | "b" | "br" | "rb");
    if !known || !matches!(bytes.get(quote), Some(b'\'' | b'"')) {
        return None;
    }
    let quote_byte = bytes[quote];
    let triple = bytes.get(quote + 1) == Some(&quote_byte) && bytes.get(quote + 2) == Some(&quote_byte);
    let delimiter = if triple { 3 } else { 1 };
    Some((quote, delimiter, triple, lower.contains('r'), lower.contains('b')))
}

fn line_end(text: &str, cursor: usize) -> usize {
    text[cursor..]
        .find(['\n', '\r'])
        .map_or(text.len(), |end| cursor + end + 1)
}

fn literal_character(text: &str, current: usize, triple: bool, part: &mut Literal) -> Option<usize> {
    let character = text[current..].chars().next()?;
    if !triple && matches!(character, '\r' | '\n') {
        return None;
    }
    part.push(character)?;
    Some(current + character.len_utf8())
}

fn raw_character(text: &str, current: usize, part: &mut Literal) -> Option<usize> {
    part.push('\\')?;
    let next = current + 1;
    let character = text.get(next..)?.chars().next()?;
    part.push(character)?;
    Some(next + character.len_utf8())
}

fn parse_literal(text: &str, cursor: &mut usize, part: &mut Literal) -> Option<()> {
    let bytes = text.as_bytes();
    let (quote, delimiter, triple, raw, is_bytes) = prefix(text, *cursor)?;
    part.bytes = is_bytes;
    let mut current = quote + delimiter;
    while current + delimiter <= bytes.len() {
        if bytes[current..].starts_with(&bytes[quote..quote + delimiter]) {
            *cursor = current + delimiter;
            return Some(());
        }
        current = if bytes[current] != b'\\' {
            literal_character(text, current, triple, part)?
        } else if raw {
            raw_character(text, current, part)?
        } else {
            escape(text, current + 1, part)?
        };
    }
    None
}

pub(super) fn literal(text: &str) -> Option<String> {
    let mut cursor = 0;
    let mut part: Option<Literal> = None;
    while cursor < text.len() {
        let character = text[cursor..].chars().next()?;
        if character.is_whitespace() {
            cursor += character.len_utf8();
            continue;
        }
        if character == '#' {
            cursor = line_end(text, cursor);
            continue;
        }
        let mut next = Literal::new(false);
        parse_literal(text, &mut cursor, &mut next)?;
        match &mut part {
            Some(joined) if joined.bytes == next.bytes => joined.value.extend(next.value),
            Some(_) => return None,
            None => part = Some(next),
        }
    }
    String::from_utf8(part?.value).ok()
}
