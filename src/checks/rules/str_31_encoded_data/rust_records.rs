use super::{MIN_ENTRIES, MIN_LENGTH, MIN_RECORDS};

pub(super) const SPLIT_SEPARATORS: &[&str] = &["|", ";", "\n", "\t", ","];
const POSITIONAL_DELIMITERS: &[(char, usize)] = &[('|', 3), ('\t', 2), (';', 3), (':', 3), (',', 3)];
const SECONDARY_DELIMITERS: &[&str] = &[":", "=", ",", "\t", "|", ";"];
const URI_PREFIXES: &[&str] = &[
    "urn:", "arn:", "http:", "https:", "mailto:", "data:", "did:", "tag:", "tel:",
];
const REGEX_TOKENS: &[&str] = &["(?", "\\d", "\\s", "\\b", "\\w", ".*", ".+"];

fn has_disqualified_syntax(row: &str) -> bool {
    let lower = row.trim_start().to_ascii_lowercase();
    if URI_PREFIXES.iter().any(|prefix| lower.starts_with(prefix)) {
        return true;
    }
    row.contains("::")
        || row.contains("://")
        || REGEX_TOKENS.iter().any(|token| row.contains(token))
        || row.bytes().any(|byte| {
            matches!(
                byte,
                b'{' | b'}' | b'[' | b']' | b'(' | b')' | b'^' | b'$' | b'*' | b'+' | b'?'
            )
        })
}

fn is_digit_colon_only(row: &str) -> bool {
    row.bytes()
        .all(|byte| byte.is_ascii_digit() || byte == b':' || byte == b'.')
}

fn is_lowercase_slug(field: &str) -> bool {
    let trimmed = field.trim();
    !trimmed.is_empty()
        && trimmed
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'_' | b'-' | b'.' | b'/'))
        && trimmed.bytes().any(|byte| byte.is_ascii_lowercase())
}

fn has_shared_first_segment(rows: &[&str], delim: char) -> bool {
    let Some(first) = rows.first().and_then(|row| row.split(delim).next()) else {
        return false;
    };
    rows.iter()
        .all(|row| row.split(delim).next().is_some_and(|head| head.trim() == first.trim()))
}

fn colon_rows_disqualified(rows: &[&str]) -> bool {
    rows.iter().all(|row| is_digit_colon_only(row.trim()))
        || has_shared_first_segment(rows, ':')
        || rows.iter().all(|row| row.split(':').all(is_lowercase_slug))
}

fn matches_positional_delimiter(rows: &[&str], delim: char, min_fields: usize) -> bool {
    let Some(first) = rows.first() else {
        return false;
    };
    let expected = first.split(delim).count();
    if expected < min_fields {
        return false;
    }
    if delim == ':' && colon_rows_disqualified(rows) {
        return false;
    }
    rows.iter().all(|row| {
        let fields: Vec<&str> = row.split(delim).collect();
        fields.len() == expected
            && fields.iter().all(|field| {
                let trimmed = field.trim();
                !trimmed.is_empty() && (delim != ',' || trimmed.split_whitespace().count() <= 3)
            })
    })
}

pub(super) fn repeated_positional_rows(rows: &[&str]) -> bool {
    if rows.len() < MIN_RECORDS || rows.iter().any(|row| has_disqualified_syntax(row)) {
        return false;
    }
    POSITIONAL_DELIMITERS
        .iter()
        .any(|&(delim, min_fields)| matches_positional_delimiter(rows, delim, min_fields))
}

fn row_has_secondary_field(row: &str, field: &str) -> bool {
    if field == ":" && (row.contains("::") || row.contains("://")) {
        return false;
    }
    row.split_once(field)
        .is_some_and(|(left, right)| !left.trim().is_empty() && !right.trim().is_empty())
}

pub(super) fn packed_split_records(value: &str, separator: &str) -> bool {
    let rows: Vec<&str> = value
        .split(separator)
        .map(str::trim)
        .filter(|row| !row.is_empty())
        .collect();
    if rows.len() < MIN_RECORDS {
        return false;
    }
    if separator == "|" && value.chars().count() >= MIN_LENGTH && rows.len() >= MIN_ENTRIES {
        return true;
    }
    SECONDARY_DELIMITERS
        .iter()
        .filter(|field| **field != separator)
        .any(|field| rows.iter().all(|row| row_has_secondary_field(row, field)))
}
