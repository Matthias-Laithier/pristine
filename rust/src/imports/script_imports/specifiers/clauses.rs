use super::lex::{is_word_byte_before, parse_specifier, skip_ident, skip_ws};

pub(super) struct SpecifierMatch<'a> {
    pub(super) start: usize,
    pub(super) end: usize,
    pub(super) specifier: &'a str,
}

fn parse_star_binding(text: &str, pos: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    if bytes.get(pos) != Some(&b'*') {
        return None;
    }
    let after_star = pos + 1;
    let ws1 = skip_ws(text, after_star);
    if ws1 == after_star || !bytes[ws1..].starts_with(b"as") {
        return Some(after_star);
    }
    let ws2 = skip_ws(text, ws1 + 2);
    if ws2 == ws1 + 2 {
        return Some(after_star);
    }
    Some(skip_ident(text, ws2).unwrap_or(after_star))
}

fn next_named_item(text: &str, cursor: usize) -> Result<usize, usize> {
    let ws1 = skip_ws(text, cursor);
    if text.as_bytes().get(ws1) == Some(&b',') {
        let ws2 = skip_ws(text, ws1 + 1);
        return skip_ident(text, ws2).ok_or(ws2);
    }
    if ws1 > cursor {
        return skip_ident(text, ws1).ok_or(ws1);
    }
    Err(ws1)
}

fn parse_named_binding(text: &str, pos: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    if bytes.get(pos) != Some(&b'{') {
        return None;
    }
    let mut cursor = skip_ws(text, pos + 1);
    if bytes.get(cursor) == Some(&b'}') {
        return Some(cursor + 1);
    }
    cursor = skip_ident(text, cursor)?;
    loop {
        match next_named_item(text, cursor) {
            Ok(next) => cursor = next,
            Err(after_ws) => return (bytes.get(after_ws) == Some(&b'}')).then_some(after_ws + 1),
        }
    }
}

fn parse_binding(text: &str, pos: usize) -> Option<usize> {
    let byte = *text.as_bytes().get(pos)?;
    if byte == b'*' {
        return parse_star_binding(text, pos);
    }
    if byte == b'{' {
        return parse_named_binding(text, pos);
    }
    let after_ident = skip_ident(text, pos)?;
    let ws1 = skip_ws(text, after_ident);
    if text.as_bytes().get(ws1) != Some(&b',') {
        return Some(after_ident);
    }
    let ws2 = skip_ws(text, ws1 + 1);
    let extra = parse_star_binding(text, ws2).or_else(|| parse_named_binding(text, ws2));
    Some(extra.unwrap_or(after_ident))
}

fn parse_binding_from_clause(text: &str, pos: usize) -> Option<(&str, usize)> {
    let after_binding = parse_binding(text, pos)?;
    let before_from = skip_ws(text, after_binding);
    let bytes = text.as_bytes();
    if bytes[before_from..].starts_with(b"from") && !is_word_byte_before(text, before_from) {
        let after_from = skip_ws(text, before_from + 4);
        return parse_specifier(text, after_from);
    }
    if bytes[pos..after_binding].ends_with(b"$from") {
        let after_from = skip_ws(text, after_binding);
        return parse_specifier(text, after_from);
    }
    None
}

fn parse_clause_after_keyword(text: &str, pos: usize) -> Option<(&str, usize)> {
    if text.as_bytes()[pos..].starts_with(b"type") {
        let ws = skip_ws(text, pos + 4);
        if ws > pos + 4
            && let Some(found) = parse_binding_from_clause(text, ws)
        {
            return Some(found);
        }
    }
    parse_binding_from_clause(text, pos)
}

fn parse_call_specifier(text: &str, open_paren: usize) -> Option<(&str, usize)> {
    let bytes = text.as_bytes();
    if bytes.get(open_paren) != Some(&b'(') {
        return None;
    }
    let arg_start = skip_ws(text, open_paren + 1);
    let (spec, after_spec) = parse_specifier(text, arg_start)?;
    let after_ws = skip_ws(text, after_spec);
    matches!(bytes.get(after_ws), Some(b',' | b')')).then_some((spec, after_ws + 1))
}

pub(super) fn match_import(text: &str, pos: usize) -> Option<SpecifierMatch<'_>> {
    let bytes = text.as_bytes();
    if !bytes[pos..].starts_with(b"import") {
        return None;
    }
    let after_kw = pos + 6;
    let ws = skip_ws(text, after_kw);
    let next = *bytes.get(ws)?;
    let (specifier, end) = if matches!(next, b'\'' | b'"' | b'`') {
        parse_specifier(text, ws)?
    } else if next == b'(' {
        parse_call_specifier(text, ws)?
    } else if ws > after_kw {
        parse_clause_after_keyword(text, ws)?
    } else {
        return None;
    };
    Some(SpecifierMatch {
        start: pos,
        end,
        specifier,
    })
}

pub(super) fn match_export(text: &str, pos: usize) -> Option<SpecifierMatch<'_>> {
    let bytes = text.as_bytes();
    if !bytes[pos..].starts_with(b"export") {
        return None;
    }
    let after_kw = pos + 6;
    let ws = skip_ws(text, after_kw);
    if ws == after_kw {
        return None;
    }
    let (specifier, end) = parse_clause_after_keyword(text, ws)?;
    Some(SpecifierMatch {
        start: pos,
        end,
        specifier,
    })
}

pub(super) fn match_require(text: &str, pos: usize) -> Option<SpecifierMatch<'_>> {
    if !text.as_bytes()[pos..].starts_with(b"require") {
        return None;
    }
    let ws = skip_ws(text, pos + 7);
    let (specifier, end) = parse_call_specifier(text, ws)?;
    Some(SpecifierMatch {
        start: pos,
        end,
        specifier,
    })
}

pub(super) fn match_url(text: &str, pos: usize) -> Option<SpecifierMatch<'_>> {
    let bytes = text.as_bytes();
    if !bytes[pos..].starts_with(b"new") {
        return None;
    }
    let ws1 = skip_ws(text, pos + 3);
    if ws1 == pos + 3 || !bytes[ws1..].starts_with(b"URL") {
        return None;
    }
    let open = skip_ws(text, ws1 + 3);
    if bytes.get(open) != Some(&b'(') {
        return None;
    }
    let (specifier, after_spec) = parse_specifier(text, skip_ws(text, open + 1))?;
    let comma = skip_ws(text, after_spec);
    if bytes.get(comma) != Some(&b',') {
        return None;
    }
    let meta = skip_ws(text, comma + 1);
    if !bytes[meta..].starts_with(b"import.meta.url") {
        return None;
    }
    let close = skip_ws(text, meta + b"import.meta.url".len());
    (bytes.get(close) == Some(&b')')).then_some(SpecifierMatch {
        start: pos,
        end: close + 1,
        specifier,
    })
}
