#[path = "imports.rs"]
mod imports;

use self::TokenKind::{Other, Punct};
pub use imports::extract_aliases;

pub const PUNCTUATION: &[char] = &['{', '}', '(', ')', '[', ']', ':', ',', '.', ';', '=', '?'];
const DECLARATION_KEYWORDS: &[&str] = &["const", "let", "var"];
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenKind {
    Str,
    Dyn,
    Spread,
    Num,
    Id,
    Punct,
    Other,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    pub kind: TokenKind,
    pub value: String,
}
impl Token {
    pub fn new(kind: TokenKind, value: impl Into<String>) -> Self {
        Self {
            kind,
            value: value.into(),
        }
    }
    pub fn punct(character: char) -> Self {
        Self::new(TokenKind::Punct, character.to_string())
    }
    pub fn is_punct(&self, character: char) -> bool {
        self.kind == TokenKind::Punct && self.value.chars().eq(std::iter::once(character))
    }
    pub fn is_id(&self, value: &str) -> bool {
        self.kind == TokenKind::Id && self.value == value
    }
}
pub fn is_declaration_keyword(value: &str) -> bool {
    DECLARATION_KEYWORDS.contains(&value)
}
fn is_identifier_start(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || byte == b'_' || byte == b'$'
}
fn escape_end(bytes: &[u8], index: usize, reject: bool) -> Option<usize> {
    (!reject && index + 1 < bytes.len() && bytes[index + 1] != b'\n').then_some(index + 2)
}
fn literal_end(bytes: &[u8], start: usize, quote: u8, literal_only: bool) -> Option<usize> {
    let mut index = start + 1;
    while index < bytes.len() {
        let byte = bytes[index];
        if byte == b'\\' {
            index = escape_end(bytes, index, literal_only && quote == b'`')?;
            continue;
        }
        if byte == b'\n' && quote != b'`' {
            return None;
        }
        if literal_only && quote == b'`' && byte == b'$' {
            return None;
        }
        if byte == quote {
            return Some(index + 1);
        }
        index += 1;
    }
    None
}
fn digits_end(bytes: &[u8], start: usize) -> usize {
    start + bytes[start..].iter().take_while(|byte| byte.is_ascii_digit()).count()
}
fn number_end(bytes: &[u8], start: usize) -> usize {
    let mut end = digits_end(bytes, start);
    if end + 1 < bytes.len() && bytes[end] == b'.' && bytes[end + 1].is_ascii_digit() {
        end = digits_end(bytes, end + 1);
    }
    end
}
fn identifier_end(bytes: &[u8], start: usize) -> usize {
    start
        + 1
        + bytes[start + 1..]
            .iter()
            .take_while(|byte| is_identifier_start(**byte) || byte.is_ascii_digit())
            .count()
}
struct Scanner<'a> {
    text: &'a str,
    bytes: &'a [u8],
    tokens: Vec<Token>,
    index: usize,
}
impl<'a> Scanner<'a> {
    fn skip_comment(&mut self) -> bool {
        if self.text[self.index..].starts_with("//") {
            self.index += 2;
            let rest = &self.text[self.index..];
            self.index += rest.find('\n').unwrap_or(rest.len());
            return true;
        }
        if self.text[self.index..].starts_with("/*") {
            if let Some(end) = self.text[self.index + 2..].find("*/") {
                self.index = self.index + 2 + end + 2;
            } else {
                self.push(TokenKind::Other, "/", 1);
            }
            return true;
        }
        false
    }
    fn push(&mut self, kind: TokenKind, value: impl Into<String>, width: usize) {
        self.tokens.push(Token::new(kind, value));
        self.index += width;
    }
    fn push_slice(&mut self, kind: TokenKind, start: usize, end: usize) {
        let content_end = if kind == TokenKind::Str { end - 1 } else { end };
        self.tokens.push(Token::new(kind, &self.text[start..content_end]));
        self.index = end;
    }
    fn template(&mut self) {
        if let Some(end) = literal_end(self.bytes, self.index, b'`', true) {
            self.push_slice(TokenKind::Str, self.index + 1, end);
            return;
        }
        if let Some(end) = literal_end(self.bytes, self.index, b'`', false) {
            self.push_slice(TokenKind::Dyn, self.index, end);
            return;
        }
        self.push(TokenKind::Other, "`", 1);
    }
    fn other(&mut self) {
        let character = self.text[self.index..].chars().next().unwrap_or('\0');
        let kind = if PUNCTUATION.contains(&character) { Punct } else { Other };
        self.push(kind, character.to_string(), character.len_utf8());
    }
    fn scan_next(&mut self) {
        let byte = self.bytes[self.index];
        if byte.is_ascii_whitespace() {
            self.index += 1;
            return;
        }
        if self.skip_comment() {
            return;
        }
        match byte {
            b'"' | b'\'' => match literal_end(self.bytes, self.index, byte, false) {
                Some(end) => self.push_slice(TokenKind::Str, self.index + 1, end),
                None => self.push(TokenKind::Other, char::from(byte).to_string(), 1),
            },
            b'`' => self.template(),
            b'=' if self.text[self.index..].starts_with("=>") => self.push(TokenKind::Dyn, "=>", 2),
            b'.' if self.text[self.index..].starts_with("...") => self.push(TokenKind::Spread, "...", 3),
            b'0'..=b'9' => {
                let end = number_end(self.bytes, self.index);
                self.push_slice(TokenKind::Num, self.index, end);
            }
            _ if is_identifier_start(byte) => {
                let end = identifier_end(self.bytes, self.index);
                self.push_slice(TokenKind::Id, self.index, end);
            }
            _ => self.other(),
        }
    }
}
pub fn tokenize(text: &str) -> Vec<Token> {
    let mut scanner = Scanner {
        text,
        bytes: text.as_bytes(),
        tokens: vec![],
        index: 0,
    };
    while scanner.index < scanner.bytes.len() {
        scanner.scan_next();
    }
    scanner.tokens
}
