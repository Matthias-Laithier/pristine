use crate::syntax::parsing::bytes::{identifier_end, is_identifier_start, skip_horizontal_space};

const KEYWORDS_BEFORE_OPERAND: &[&str] = &[
    "and", "assert", "await", "del", "elif", "else", "if", "is", "not", "or", "raise", "while", "with",
];

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PreviousToken {
    Operand,
    BeforeListItem,
    Other,
}

pub(super) struct Bracket {
    pub(super) open: u8,
    pub(super) holds_undelimited_list: bool,
}

impl PreviousToken {
    pub(super) fn from_word(word: &str) -> Self {
        match word {
            "return" | "yield" | "in" => Self::BeforeListItem,
            _ if KEYWORDS_BEFORE_OPERAND.contains(&word) => Self::Other,
            _ => Self::Operand,
        }
    }
}

pub(super) fn undelimited_splat_is_unsupported(bytes: &[u8], after_star: usize) -> bool {
    let start = skip_horizontal_space(bytes, after_star);
    match bytes.get(start) {
        Some(b'(' | b'[' | b'{' | b'\'' | b'"' | b'+' | b'-' | b'~') => true,
        Some(&byte) if is_identifier_start(byte) => {
            let end = identifier_end(bytes, start);
            let string_prefix = matches!(bytes.get(end), Some(b'\'' | b'"'));
            string_prefix || bytes.get(start..end) == Some(b"await")
        }
        _ => false,
    }
}

pub(super) fn matching_open(bracket: u8) -> u8 {
    match bracket {
        b')' => b'(',
        b']' => b'[',
        _ => b'{',
    }
}
