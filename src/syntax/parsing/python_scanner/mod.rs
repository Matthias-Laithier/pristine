use self::tokens::{Bracket, PreviousToken, undelimited_splat_is_unsupported};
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

    fn complete(text: &'a str) -> Option<Self> {
        let mut scan = Self::new(text);
        while scan.cursor < scan.bytes.len() {
            scan.step()?;
        }
        scan.brackets.is_empty().then_some(scan)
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
            b'*' => self.star(),
            b'\'' | b'"' => self.quoted()?,
            byte if is_identifier_start(byte) => self.identifier(),
            byte => self.advance(PreviousToken::from_symbol(byte)),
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
        if self.at_undelimited_list_item() && undelimited_splat_is_unsupported(self.bytes, self.cursor + 1) {
            self.unsupported_splats.push(self.cursor);
        }
        self.advance(PreviousToken::Other);
    }

    fn at_undelimited_list_item(&self) -> bool {
        self.previous == PreviousToken::BeforeListItem
            && self
                .brackets
                .last()
                .is_none_or(|bracket| bracket.holds_undelimited_list)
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

    fn open(&mut self, open: u8) {
        self.brackets.push(Bracket::opened_after(self.previous, open));
        self.advance(PreviousToken::BeforeListItem);
    }

    fn close(&mut self, close: u8) -> Option<()> {
        self.brackets.pop().filter(|bracket| bracket.close == close)?;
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
        match word {
            "lazy" if self.statement_start && self.precedes_import() => self.lazy_keywords.push(start),
            "yield" => self.enter_yielded_list(),
            _ => {}
        }
        self.previous = PreviousToken::from_word(word);
        self.statement_start = false;
    }

    fn precedes_import(&self) -> bool {
        let next = skip_horizontal_space(self.bytes, self.cursor);
        next > self.cursor && lazy_import_keyword(self.text, self.bytes, next).is_some()
    }

    fn enter_yielded_list(&mut self) {
        if let Some(bracket) = self.brackets.last_mut() {
            bracket.holds_undelimited_list = true;
        }
    }
}

pub fn lazy_keyword_positions(text: &str) -> Vec<usize> {
    PythonScan::complete(text).map_or_else(Vec::new, |scan| scan.lazy_keywords)
}

pub(super) fn unsupported_splat_positions(text: &str) -> Vec<usize> {
    PythonScan::complete(text).map_or_else(Vec::new, |scan| scan.unsupported_splats)
}
