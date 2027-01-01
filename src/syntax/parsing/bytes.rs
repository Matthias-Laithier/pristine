const INDENT_WIDTH: usize = 8;

pub(super) struct Indentation {
    pub(super) column: usize,
    pub(super) alternate: usize,
}

pub(super) fn indentation(whitespace: &[u8]) -> Indentation {
    let mut measured = Indentation {
        column: 0,
        alternate: 0,
    };
    for &byte in whitespace {
        match byte {
            b' ' => {
                measured.column += 1;
                measured.alternate += 1;
            }
            b'\t' => {
                measured.column = (measured.column / INDENT_WIDTH + 1) * INDENT_WIDTH;
                measured.alternate += 1;
            }
            0x0c => {
                measured.column = 0;
                measured.alternate = 0;
            }
            _ => {}
        }
    }
    measured
}

pub(super) fn valid_indentation(whitespace: &[u8], indents: &mut Vec<(usize, usize)>) -> bool {
    let measured = indentation(whitespace);
    let mut dedented = false;
    while measured.column < indents.last().map_or(0, |(width, _)| *width) {
        indents.pop();
        dedented = true;
    }
    let Some(&(current, current_alternate)) = indents.last() else {
        return false;
    };
    if measured.column == current {
        return measured.alternate == current_alternate;
    }
    if dedented {
        return false;
    }
    indents.push((measured.column, measured.alternate));
    true
}

pub(super) fn skip_horizontal_space(bytes: &[u8], mut cursor: usize) -> usize {
    while cursor < bytes.len() && matches!(bytes[cursor], b' ' | b'\t' | 0x0c) {
        cursor += 1;
    }
    cursor
}

pub(super) fn skip_line(bytes: &[u8], mut cursor: usize) -> usize {
    while cursor < bytes.len() && !matches!(bytes[cursor], b'\r' | b'\n') {
        cursor += 1;
    }
    cursor
}

pub(super) fn skip_newline(bytes: &[u8], cursor: usize) -> usize {
    if bytes.get(cursor) == Some(&b'\r') && bytes.get(cursor + 1) == Some(&b'\n') {
        cursor + 2
    } else {
        cursor + 1
    }
}

pub(super) fn skip_string(bytes: &[u8], start: usize) -> Option<usize> {
    let quote = *bytes.get(start)?;
    let triple = bytes.get(start + 1) == Some(&quote) && bytes.get(start + 2) == Some(&quote);
    let mut cursor = start + if triple { 3 } else { 1 };
    while let Some(&byte) = bytes.get(cursor) {
        if byte == b'\\' {
            cursor = skip_escape(bytes, cursor + 1);
            continue;
        }
        if !triple && matches!(byte, b'\r' | b'\n') {
            return None;
        }
        if let Some(end) = closing_quote(bytes, cursor, quote, triple) {
            return Some(end);
        }
        cursor += 1;
    }
    None
}

fn closing_quote(bytes: &[u8], cursor: usize, quote: u8, triple: bool) -> Option<usize> {
    if !triple {
        return (bytes[cursor] == quote).then_some(cursor + 1);
    }
    (bytes[cursor] == quote && bytes.get(cursor + 1) == Some(&quote) && bytes.get(cursor + 2) == Some(&quote))
        .then_some(cursor + 3)
}

fn skip_escape(bytes: &[u8], cursor: usize) -> usize {
    if bytes.get(cursor) == Some(&b'\r') && bytes.get(cursor + 1) == Some(&b'\n') {
        cursor + 2
    } else {
        cursor + 1
    }
}

pub(super) fn is_identifier_start(byte: u8) -> bool {
    byte == b'_' || byte.is_ascii_alphabetic()
}

fn is_identifier_continue(byte: u8) -> bool {
    byte == b'_' || byte.is_ascii_alphanumeric()
}

pub(super) fn identifier_end(bytes: &[u8], start: usize) -> usize {
    let rest = bytes.get(start..).unwrap_or_default();
    start + rest.iter().take_while(|&&byte| is_identifier_continue(byte)).count()
}

pub(super) fn lazy_import_keyword(text: &str, bytes: &[u8], start: usize) -> Option<usize> {
    if !is_identifier_start(*bytes.get(start)?) {
        return None;
    }
    let end = identifier_end(bytes, start);
    match text.get(start..end) {
        Some("import" | "from") => Some(end),
        _ => None,
    }
}
