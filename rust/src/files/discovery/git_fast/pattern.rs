use globset::{Glob, GlobBuilder};

const UNSUPPORTED_PATTERN_CHARS: &[char] = &['\\', '{', '}'];
pub(super) const UNSUPPORTED_PREFIX_CHARS: &[char] = &['*', '?', '[', ']', '{', '}', '\\'];

pub(super) struct ParsedLine<'a> {
    pub pattern: &'a str,
    pub dir_only: bool,
    pub anchored: bool,
    pub negated: bool,
}

fn is_safe_class_char(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.')
}

fn is_valid_range(lo: u8, hi: u8) -> bool {
    if lo > hi {
        return false;
    }
    (lo.is_ascii_digit() && hi.is_ascii_digit())
        || (lo.is_ascii_lowercase() && hi.is_ascii_lowercase())
        || (lo.is_ascii_uppercase() && hi.is_ascii_uppercase())
}

fn consume_bracket_item(bytes: &[u8], index: usize) -> Option<usize> {
    let current = *bytes.get(index)?;
    if !is_safe_class_char(current) {
        return None;
    }
    if bytes.get(index + 1) != Some(&b'-') {
        return Some(index + 1);
    }
    let end = *bytes.get(index + 2)?;
    is_valid_range(current, end).then_some(index + 3)
}

fn is_safe_bracket_inner(bytes: &[u8]) -> bool {
    if bytes.is_empty() {
        return false;
    }
    let mut index = 0usize;
    while index < bytes.len() {
        let Some(next) = consume_bracket_item(bytes, index) else {
            return false;
        };
        index = next;
    }
    true
}

fn has_valid_brackets(pattern: &str) -> bool {
    let mut rest = pattern;
    while let Some(pos) = rest.find(['[', ']']) {
        if rest.as_bytes()[pos] == b']' {
            return false;
        }
        let after_open = &rest[pos + 1..];
        let Some(close) = after_open.find(']') else {
            return false;
        };
        if !is_safe_bracket_inner(&after_open.as_bytes()[..close]) {
            return false;
        }
        rest = &after_open[close + 1..];
    }
    true
}

fn has_unsupported_double_star(pattern: &str) -> bool {
    pattern
        .split('/')
        .any(|segment| segment.contains("**") && segment != "**")
}

fn is_supported_body(body: &str) -> bool {
    !body.contains(UNSUPPORTED_PATTERN_CHARS) && !body.contains('!') && !body.contains("//") && has_valid_brackets(body)
}

pub(super) fn parse_line(raw: &str) -> Option<Option<ParsedLine<'_>>> {
    let trimmed = raw.strip_suffix('\r').unwrap_or(raw).trim_end_matches(' ');
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return Some(None);
    }
    let (negated, body) = trimmed.strip_prefix('!').map_or((false, trimmed), |rest| (true, rest));
    if !is_supported_body(body) {
        return None;
    }
    let dir_only = body.ends_with('/');
    let without_trailing = body.trim_end_matches('/');
    if without_trailing.is_empty() {
        return Some(None);
    }
    let anchored = without_trailing.contains('/');
    let pattern = without_trailing.strip_prefix('/').unwrap_or(without_trailing);
    if pattern.is_empty() || has_unsupported_double_star(pattern) {
        return None;
    }
    Some(Some(ParsedLine {
        pattern,
        dir_only,
        anchored,
        negated,
    }))
}

pub(super) fn expand_glob(parsed: &ParsedLine<'_>, prefix: &str) -> String {
    if parsed.anchored {
        return match prefix.is_empty() {
            true => parsed.pattern.to_string(),
            false => format!("{prefix}/{}", parsed.pattern),
        };
    }
    match prefix.is_empty() {
        true => format!("**/{}", parsed.pattern),
        false => format!("{prefix}/**/{}", parsed.pattern),
    }
}

pub(super) fn compile_glob(pattern: &str, ignore_case: bool) -> Option<Glob> {
    GlobBuilder::new(pattern)
        .literal_separator(true)
        .case_insensitive(ignore_case)
        .build()
        .ok()
}
