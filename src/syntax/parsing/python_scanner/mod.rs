use self::tokens::{Bracket, PreviousToken, matching_open, undelimited_splat_is_unsupported};
use super::bytes::{
    identifier_end, is_identifier_start, lazy_import_keyword, skip_horizontal_space, skip_line, skip_newline,
    skip_string, valid_indentation,
};

mod tokens;

struct PythonScan<'a> {
    text: &'a str,
    bytes: &'a [u8],
    lazy_keywords: Vec<usize>,
    unsupported_splats: Vec<usize>,
    previous: PreviousToken,
    cursor: usize,
    statement_start: bool,
    line_start: bool,
    line_indent_start: usize,
    brackets: Vec<Bracket>,
    indents: Vec<(usize, usize)>,
}

impl<'a> PythonScan<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            text,
            bytes: text.as_bytes(),
            lazy_keywords: Vec::new(),
            unsupported_splats: Vec::new(),
            previous: PreviousToken::BeforeListItem,
            cursor: 0,
            statement_start: true,
            line_start: true,
            line_indent_start: 0,
            brackets: Vec::new(),
            indents: vec![(0, 0)],
        }
    }

    fn run(&mut self) -> Option<()> {
        while self.cursor < self.bytes.len() {
            self.step()?;
        }
        self.brackets.is_empty().then_some(())
    }

    fn step(&mut self) -> Option<()> {
        if self.starts_statement_line() {
            if self.brackets.is_empty() && !self.indent_valid() {
                return None;
            }
            self.line_start = false;
        }
        match self.byte() {
            b' ' | b'\t' | 0x0c => self.cursor += 1,
            b'#' => self.cursor = skip_line(self.bytes, self.cursor),
            b'\r' | b'\n' => self.newline(),
            b'\\' if matches!(self.bytes.get(self.cursor + 1), Some(b'\r' | b'\n')) => {
                self.cursor = skip_newline(self.bytes, self.cursor + 1);
            }
            open @ (b'(' | b'[' | b'{') => self.open(open),
            close @ (b')' | b']' | b'}') => self.close(close)?,
            b';' => {
                self.advance(PreviousToken::BeforeListItem);
                self.statement_start = true;
            }
            b',' | b'=' | b':' => self.advance(PreviousToken::BeforeListItem),
            b'*' => self.star(),
            b'\'' | b'"' => self.quoted()?,
            byte if is_identifier_start(byte) => self.identifier(),
            byte if byte.is_ascii_digit() || !byte.is_ascii() => self.advance(PreviousToken::Operand),
            _ => self.advance(PreviousToken::Other),
        }
        Some(())
    }

    fn starts_statement_line(&self) -> bool {
        self.line_start && !matches!(self.byte(), b' ' | b'\t' | 0x0c | b'#' | b'\r' | b'\n')
    }

    fn indent_valid(&mut self) -> bool {
        valid_indentation(&self.bytes[self.line_indent_start..self.cursor], &mut self.indents)
    }

    fn byte(&self) -> u8 {
        self.bytes[self.cursor]
    }

    fn advance(&mut self, previous: PreviousToken) {
        self.cursor += 1;
        self.previous = previous;
        self.statement_start = false;
    }

    fn star(&mut self) {
        let in_undelimited_list = self
            .brackets
            .last()
            .is_none_or(|bracket| bracket.holds_undelimited_list);
        if in_undelimited_list
            && self.previous == PreviousToken::BeforeListItem
            && undelimited_splat_is_unsupported(self.bytes, self.cursor + 1)
        {
            self.unsupported_splats.push(self.cursor);
        }
        self.advance(PreviousToken::Other);
    }

    fn newline(&mut self) {
        if self.brackets.is_empty() {
            self.previous = PreviousToken::BeforeListItem;
        }
        self.cursor = skip_newline(self.bytes, self.cursor);
        self.statement_start = true;
        self.line_start = true;
        self.line_indent_start = self.cursor;
    }

    fn open(&mut self, bracket: u8) {
        self.brackets.push(Bracket {
            open: bracket,
            holds_undelimited_list: bracket == b'[' && self.previous == PreviousToken::Operand,
        });
        self.advance(PreviousToken::BeforeListItem);
    }

    fn close(&mut self, bracket: u8) -> Option<()> {
        if self.brackets.pop()?.open != matching_open(bracket) {
            return None;
        }
        self.advance(PreviousToken::Operand);
        Some(())
    }

    fn quoted(&mut self) -> Option<()> {
        self.cursor = skip_string(self.bytes, self.cursor)?;
        self.previous = PreviousToken::Operand;
        self.statement_start = false;
        Some(())
    }

    fn identifier(&mut self) {
        let start = self.cursor;
        self.cursor = identifier_end(self.bytes, start);
        let word = self.text.get(start..self.cursor).unwrap_or_default();
        if self.statement_start && word == "lazy" {
            let next = skip_horizontal_space(self.bytes, self.cursor);
            if next > self.cursor && lazy_import_keyword(self.text, self.bytes, next).is_some() {
                self.lazy_keywords.push(start);
            }
        }
        if word == "yield"
            && let Some(bracket) = self.brackets.last_mut()
        {
            bracket.holds_undelimited_list = true;
        }
        self.previous = PreviousToken::from_word(word);
        self.statement_start = false;
    }
}

pub fn lazy_keyword_positions(text: &str) -> Vec<usize> {
    let mut scan = PythonScan::new(text);
    if scan.run().is_none() {
        return Vec::new();
    }
    scan.lazy_keywords
}

pub(super) fn unsupported_splat_positions(text: &str) -> Vec<usize> {
    let mut scan = PythonScan::new(text);
    if scan.run().is_none() {
        return Vec::new();
    }
    scan.unsupported_splats
}
