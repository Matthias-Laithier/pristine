use super::lex::{is_word_byte_at, skip_ident, skip_ws};
use super::patterns::MAX_NAMED_IMPORT_LINES;

fn named_spec(specifier: &str) -> Option<String> {
    let trimmed = specifier.trim();
    if trimmed.starts_with("type") {
        let ws = skip_ws(trimmed, 4);
        if ws > 4
            && let Some(end) = skip_ident(trimmed, ws)
        {
            return Some(trimmed[ws..end].to_string());
        }
    }
    let end = skip_ident(trimmed, 0)?;
    Some(trimmed[..end].to_string())
}

fn named_import_brace(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    let pos = skip_ws(text, 0);
    if !bytes[pos..].starts_with(b"import") && !bytes[pos..].starts_with(b"export") {
        return None;
    }
    let ws1 = skip_ws(text, pos + 6);
    if ws1 == pos + 6 {
        return None;
    }
    let mut brace = ws1;
    if bytes[brace..].starts_with(b"type") {
        let ws2 = skip_ws(text, brace + 4);
        if ws2 > brace + 4 {
            brace = ws2;
        }
    }
    (bytes.get(brace) == Some(&b'{')).then_some(brace)
}

pub(super) fn parse_named_import(text: &str) -> Option<Vec<String>> {
    let bytes = text.as_bytes();
    let body_start = named_import_brace(text)? + 1;
    let rel_close = memchr::memchr(b'}', &bytes[body_start..])?;
    if rel_close == 0 {
        return None;
    }
    let body_end = body_start + rel_close;
    let before_from = skip_ws(text, body_end + 1);
    if before_from == body_end + 1 || !bytes[before_from..].starts_with(b"from") {
        return None;
    }
    let before_quote = skip_ws(text, before_from + 4);
    if before_quote == before_from + 4 || !matches!(bytes.get(before_quote), Some(b'\'' | b'"' | b'`')) {
        return None;
    }
    Some(text[body_start..body_end].split(',').filter_map(named_spec).collect())
}

pub(super) fn line_starts_up_to(bytes: &[u8], max_lines: usize) -> Vec<usize> {
    if bytes.is_empty() {
        return Vec::new();
    }
    let mut starts = Vec::with_capacity(max_lines.min(64) + 1);
    starts.push(0);
    for nl in memchr::memchr_iter(b'\n', bytes) {
        if nl + 1 >= bytes.len() {
            break;
        }
        starts.push(nl + 1);
        if starts.len() > max_lines {
            break;
        }
    }
    starts
}

pub(super) fn encoded_row_for_line(text: &str, starts: &[usize], line: usize) -> Option<String> {
    let start_idx = line.saturating_sub(1);
    let byte_start = *starts.get(start_idx)?;
    let byte_end = starts
        .get(start_idx + MAX_NAMED_IMPORT_LINES)
        .copied()
        .unwrap_or(text.len());
    let names = parse_named_import(&text[byte_start..byte_end])?;
    Some(format!("{line}:{}", names.join(",")))
}

fn type_named_specifier(text: &str) -> bool {
    let Some(rest) = text.strip_prefix("type") else {
        return false;
    };
    if !rest.starts_with(char::is_whitespace) {
        return false;
    }
    let mut words = rest.split_whitespace();
    if words.next().is_none_or(|word| word == "as") {
        return false;
    }
    match words.next() {
        None => true,
        Some("as") => words.next().is_some_and(|second| !second.is_empty()) && words.next().is_none(),
        Some(_) => false,
    }
}

fn is_top_level_type_clause(statement: &str, ws1: usize) -> bool {
    if !statement.as_bytes()[ws1..].starts_with(b"type") {
        return false;
    }
    let ws2 = skip_ws(statement, ws1 + 4);
    if ws2 == ws1 + 4 {
        return false;
    }
    let rest = &statement[ws2..];
    let from_boundary =
        rest == "from" || rest.starts_with("from ") || rest.starts_with("from\t") || rest.starts_with("from\n");
    let typed = rest
        .chars()
        .next()
        .is_some_and(|ch| ch.is_alphanumeric() || matches!(ch, '_' | '$' | '*' | '{'));
    !from_boundary && typed
}

fn is_named_type_only_body(body: &str) -> bool {
    let mut saw_item = false;
    for item in body.split(',').map(str::trim).filter(|item| !item.is_empty()) {
        saw_item = true;
        if !type_named_specifier(item) {
            return false;
        }
    }
    saw_item
}

pub(super) fn is_type_only_statement(statement: &str) -> bool {
    let bytes = statement.as_bytes();
    if !bytes.starts_with(b"import") && !bytes.starts_with(b"export") {
        return false;
    }
    let ws1 = skip_ws(statement, 6);
    if ws1 > 6 && is_top_level_type_clause(statement, ws1) {
        return true;
    }
    if bytes.get(ws1) != Some(&b'{') {
        return false;
    }
    let body_start = ws1 + 1;
    let Some(rel_close) = memchr::memchr(b'}', &bytes[body_start..]) else {
        return false;
    };
    let body_end = body_start + rel_close;
    let before_from = skip_ws(statement, body_end + 1);
    if !bytes[before_from..].starts_with(b"from") || is_word_byte_at(statement, before_from + 4) {
        return false;
    }
    is_named_type_only_body(&statement[body_start..body_end])
}
