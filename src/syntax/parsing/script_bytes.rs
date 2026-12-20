use std::borrow::Cow;
use std::sync::LazyLock;

use memchr::memmem;
use regex::{Captures, Regex};

use super::bytes::skip_horizontal_space;
use crate::syntax::Language;

const TYPEOF_STUB: &str = "typeof _";

static TYPEOF_IMPORT: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r#"\btypeof[ \t]+import[ \t]*\([ \t]*(?:"(?:\\.|[^\\'"\n])*"|'(?:\\.|[^\\'"\n])*')[ \t]*\)"#).ok()
});

pub fn normalized_script_bytes(text: &str, language: Language) -> Option<Vec<u8>> {
    if !matches!(language, Language::TypeScript | Language::Tsx) {
        return None;
    }
    let bytes = text.as_bytes();
    let mut output: Cow<'_, [u8]> = Cow::Borrowed(bytes);
    if memchr::memchr(b'*', bytes).is_some() && memmem::find(bytes, b"export").is_some() {
        replace_export_type_star(&mut output);
    }
    if memmem::find(output.as_ref(), b"typeof").is_some() && memmem::find(output.as_ref(), b"import").is_some() {
        replace_typeof_import(&mut output);
    }
    if language == Language::Tsx && memchr::memchr(b'&', output.as_ref()).is_some() {
        normalize_jsx_amps(&mut output);
    }
    match output {
        Cow::Owned(modified) => Some(modified),
        Cow::Borrowed(_) => None,
    }
}

fn skip_space_or_tab(bytes: &[u8], mut cursor: usize) -> usize {
    while cursor < bytes.len() && matches!(bytes[cursor], b' ' | b'\t') {
        cursor += 1;
    }
    cursor
}

fn find_export_type_star_offset(line: &[u8]) -> Option<usize> {
    let mut cursor = skip_space_or_tab(line, 0);
    if !line[cursor..].starts_with(b"export") {
        return None;
    }
    cursor += b"export".len();
    let after_export = skip_space_or_tab(line, cursor);
    if after_export == cursor || !line[after_export..].starts_with(b"type") {
        return None;
    }
    let type_end = after_export + b"type".len();
    let after_type = skip_space_or_tab(line, type_end);
    (after_type > type_end && line.get(after_type) == Some(&b'*')).then_some(after_export)
}

fn replace_export_type_star(output: &mut Cow<'_, [u8]>) {
    let mut offsets = Vec::new();
    let bytes = output.as_ref();
    let mut line_start = 0usize;
    while line_start < bytes.len() {
        let line_end = memchr::memchr(b'\n', &bytes[line_start..]).map_or(bytes.len(), |rel| line_start + rel);
        if let Some(rel_type) = find_export_type_star_offset(&bytes[line_start..line_end]) {
            offsets.push(line_start + rel_type);
        }
        line_start = if line_end < bytes.len() {
            line_end + 1
        } else {
            bytes.len()
        };
    }
    if offsets.is_empty() {
        return;
    }
    let buf = output.to_mut();
    for pos in offsets {
        buf[pos..pos + 4].copy_from_slice(b"    ");
    }
}

fn replace_typeof_import(output: &mut Cow<'_, [u8]>) {
    let Some(pattern) = TYPEOF_IMPORT.as_ref() else {
        return;
    };
    let Ok(text) = std::str::from_utf8(output.as_ref()) else {
        return;
    };
    if !pattern.is_match(text) {
        return;
    }
    let replaced = pattern.replace_all(text, |captures: &Captures<'_>| {
        let mut replacement = String::with_capacity(captures[0].len());
        replacement.push_str(TYPEOF_STUB);
        replacement.extend(std::iter::repeat_n(' ', captures[0].len() - TYPEOF_STUB.len()));
        replacement
    });
    if let Cow::Owned(owned) = replaced {
        *output = Cow::Owned(owned.into_bytes());
    }
}

fn collect_attribute_amps(bytes: &[u8], equal: usize, positions: &mut Vec<usize>) {
    let start = skip_horizontal_space(bytes, equal + 1);
    let Some(&quote) = bytes.get(start).filter(|&&byte| matches!(byte, b'"' | b'\'')) else {
        return;
    };
    let mut cursor = start + 1;
    while let Some(&byte) = bytes.get(cursor) {
        if byte == quote || byte == b'\n' {
            return;
        }
        match amp_step(bytes, cursor, quote) {
            AmpStep::Skip => cursor += 1,
            AmpStep::Resume(end) => cursor = end,
            AmpStep::Found(end) => {
                positions.push(cursor);
                cursor = end;
            }
            AmpStep::Broken => return,
        }
    }
}

fn normalize_jsx_amps(output: &mut Cow<'_, [u8]>) {
    let bytes = output.as_ref();
    let mut positions = Vec::new();
    for equal in memchr::memchr_iter(b'=', bytes) {
        collect_attribute_amps(bytes, equal, &mut positions);
    }
    if positions.is_empty() {
        return;
    }
    let buf = output.to_mut();
    for position in positions {
        buf[position] = b'_';
    }
}

enum AmpStep {
    Skip,
    Resume(usize),
    Found(usize),
    Broken,
}

fn amp_step(bytes: &[u8], cursor: usize, quote: u8) -> AmpStep {
    if bytes[cursor] != b'&' || !bytes.get(cursor + 1).is_some_and(u8::is_ascii_alphabetic) {
        return AmpStep::Skip;
    }
    let mut end = cursor + 2;
    while bytes.get(end).is_some_and(u8::is_ascii_alphanumeric) {
        end += 1;
    }
    let mut lookahead = end;
    while let Some(&byte) = bytes.get(lookahead) {
        if byte == quote || byte == b'&' {
            return AmpStep::Found(end);
        }
        if byte == b';' {
            return AmpStep::Resume(end);
        }
        if byte == b'\n' {
            return AmpStep::Broken;
        }
        lookahead += 1;
    }
    AmpStep::Broken
}

#[cfg(test)]
mod tests {
    use super::normalized_script_bytes;
    use crate::syntax::Language;

    #[test]
    fn export_type_star_accepts_only_space_and_tab() {
        let valid = "\texport \t type\t * from './a';\n";
        let normalized = normalized_script_bytes(valid, Language::TypeScript).expect("space/tab normalizes");
        assert_eq!(
            String::from_utf8(normalized).expect("utf8"),
            valid.replace("type", "    ")
        );
        for invalid in [
            "\x0cexport type * from './a';\n",
            "export\x0ctype * from './a';\n",
            "export type\x0c* from './a';\n",
        ] {
            assert!(normalized_script_bytes(invalid, Language::TypeScript).is_none());
        }
    }
}
