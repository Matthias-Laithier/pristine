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
    pub(super) close: u8,
    pub(super) holds_undelimited_list: bool,
}

impl Bracket {
    pub(super) fn opened_after(previous: PreviousToken, open: u8) -> Self {
        let close = match open {
            b'(' => b')',
            b'[' => b']',
            _ => b'}',
        };
        let is_subscript = open == b'[' && previous == PreviousToken::Operand;
        Self {
            close,
            holds_undelimited_list: is_subscript,
        }
    }
}

impl PreviousToken {
    pub(super) fn from_symbol(byte: u8) -> Self {
        match byte {
            b',' | b'=' | b':' => Self::BeforeListItem,
            b'0'..=b'9' | 0x80.. => Self::Operand,
            _ => Self::Other,
        }
    }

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
