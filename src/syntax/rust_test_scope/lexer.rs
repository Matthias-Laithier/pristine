use super::literals::{raw_string_header, skip_char_literal, skip_quoted_string, skip_raw_string};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Token<'a> {
    Hash,
    Bang,
    LBracket,
    RBracket,
    LParen,
    RParen,
    LBrace,
    RBrace,
    Semicolon,
    Comma,
    Eq,
    ColonColon,
    Ident(&'a str),
    Literal,
    Other,
}

#[derive(Clone, Copy)]
pub(crate) struct Lexer<'a> {
    source: &'a str,
    pos: usize,
}

impl<'a> Lexer<'a> {
    pub(crate) fn new(source: &'a str) -> Self {
        Self { source, pos: 0 }
    }

    pub(crate) fn position(&self) -> usize {
        self.pos
    }

    fn rest(&self) -> &'a str {
        self.source.get(self.pos..).unwrap_or("")
    }

    fn peek_byte(&self) -> Option<u8> {
        self.source.as_bytes().get(self.pos).copied()
    }

    fn skip_one_trivia(&mut self) -> bool {
        let start = self.pos;
        self.pos = self.source.len() - self.rest().trim_start().len();
        if self.rest().starts_with("//") {
            self.pos = self
                .rest()
                .find('\n')
                .map_or(self.source.len(), |offset| self.pos + offset + 1);
        } else if self.rest().starts_with("/*") {
            self.skip_block_comment();
        }
        self.pos != start
    }

    fn skip_trivia(&mut self) {
        while self.skip_one_trivia() {}
    }

    fn skip_block_comment(&mut self) {
        self.pos += 2;
        let mut depth = 1usize;
        while depth > 0 && self.pos < self.source.len() {
            let rest = self.rest();
            if rest.starts_with("/*") {
                depth += 1;
                self.pos += 2;
            } else if rest.starts_with("*/") {
                depth -= 1;
                self.pos += 2;
            } else {
                self.advance_char();
            }
        }
    }

    pub(crate) fn next_token(&mut self) -> Option<Token<'a>> {
        self.skip_trivia();
        let byte = self.peek_byte()?;
        if let Some(token) = self.try_punctuation(byte).or_else(|| self.try_literal_or_raw_ident()) {
            return Some(token);
        }
        if byte.is_ascii_alphabetic() || byte == b'_' {
            return Some(self.read_ident());
        }
        self.advance_char();
        Some(Token::Other)
    }

    pub(crate) fn peek_token(&self) -> Option<Token<'a>> {
        let mut clone = *self;
        clone.next_token()
    }

    fn advance_char(&mut self) {
        if let Some(ch) = self.rest().chars().next() {
            self.pos += ch.len_utf8();
        }
    }

    fn try_punctuation(&mut self, byte: u8) -> Option<Token<'a>> {
        if byte == b':' && self.rest().starts_with("::") {
            self.pos += 2;
            return Some(Token::ColonColon);
        }
        let token = match byte {
            b'#' => Token::Hash,
            b'!' => Token::Bang,
            b'[' => Token::LBracket,
            b']' => Token::RBracket,
            b'(' => Token::LParen,
            b')' => Token::RParen,
            b'{' => Token::LBrace,
            b'}' => Token::RBrace,
            b';' => Token::Semicolon,
            b',' => Token::Comma,
            b'=' => Token::Eq,
            _ => return None,
        };
        self.pos += 1;
        Some(token)
    }

    fn try_literal_or_raw_ident(&mut self) -> Option<Token<'a>> {
        let rest = self.rest();
        if rest.starts_with('"') {
            self.pos = skip_quoted_string(self.source, self.pos);
            return Some(Token::Literal);
        }
        if rest.starts_with("b\"") || rest.starts_with("c\"") {
            self.pos = skip_quoted_string(self.source, self.pos + 1);
            return Some(Token::Literal);
        }
        if let Some((prefix_len, hashes)) = raw_string_header(rest) {
            self.pos = skip_raw_string(self.source, self.pos + prefix_len, hashes);
            return Some(Token::Literal);
        }
        if let Some(len) = skip_char_literal(rest) {
            self.pos += len;
            return Some(Token::Literal);
        }
        if rest.starts_with("r#")
            && rest
                .as_bytes()
                .get(2)
                .is_some_and(|b| b.is_ascii_alphabetic() || *b == b'_')
        {
            self.pos += 2;
            return Some(self.read_ident());
        }
        None
    }

    fn read_ident(&mut self) -> Token<'a> {
        let start = self.pos;
        while self.peek_byte().is_some_and(|b| b.is_ascii_alphanumeric() || b == b'_') {
            self.pos += 1;
        }
        Token::Ident(&self.source[start..self.pos])
    }
}
