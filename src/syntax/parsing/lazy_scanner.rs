use std::borrow::Cow;
use std::sync::LazyLock;

use regex::Regex;

use super::bytes::{
    is_identifier_continue, is_identifier_start, lazy_import_keyword, skip_horizontal_space, skip_line, skip_newline,
    skip_string, valid_indentation,
};
use crate::syntax::Language;

const LAZY_KEYWORD_WIDTH: usize = 4;

static LAZY_IMPORT_PATTERN: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\blazy\s+(?:import|from)\b").ok());

struct LazyScan<'a> {
    text: &'a str,
    bytes: &'a [u8],
    positions: Vec<usize>,
    cursor: usize,
    statement_start: bool,
    line_start: bool,
    line_indent_start: usize,
    brackets: Vec<u8>,
    indents: Vec<(usize, usize)>,
}

impl<'a> LazyScan<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            text,
            bytes: text.as_bytes(),
            positions: Vec::new(),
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
                self.cursor += 1;
                self.statement_start = true;
            }
            b'\'' | b'"' => self.quoted()?,
            byte if is_identifier_start(byte) => self.identifier(),
            _ => {
                self.cursor += 1;
                self.statement_start = false;
            }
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

    fn newline(&mut self) {
        self.cursor = skip_newline(self.bytes, self.cursor);
        self.statement_start = true;
        self.line_start = true;
        self.line_indent_start = self.cursor;
    }

    fn open(&mut self, bracket: u8) {
        self.brackets.push(bracket);
        self.cursor += 1;
        self.statement_start = false;
    }

    fn close(&mut self, bracket: u8) -> Option<()> {
        if self.brackets.pop() != Some(matching_open(bracket)) {
            return None;
        }
        self.cursor += 1;
        self.statement_start = false;
        Some(())
    }

    fn quoted(&mut self) -> Option<()> {
        self.cursor = skip_string(self.bytes, self.cursor)?;
        self.statement_start = false;
        Some(())
    }

    fn identifier(&mut self) {
        let start = self.cursor;
        self.cursor += 1;
        while self.cursor < self.bytes.len() && is_identifier_continue(self.bytes[self.cursor]) {
            self.cursor += 1;
        }
        if self.statement_start && self.text.get(start..self.cursor) == Some("lazy") {
            let next = skip_horizontal_space(self.bytes, self.cursor);
            if next > self.cursor && lazy_import_keyword(self.text, self.bytes, next).is_some() {
                self.positions.push(start);
            }
        }
        self.statement_start = false;
    }
}

pub fn lazy_keyword_positions(text: &str) -> Vec<usize> {
    let mut scan = LazyScan::new(text);
    if scan.run().is_none() {
        return Vec::new();
    }
    std::mem::take(&mut scan.positions)
}

pub fn parser_bytes<'a>(text: &'a str, language: Language, source_bytes: Option<&'a [u8]>) -> Cow<'a, [u8]> {
    let original = source_bytes.unwrap_or(text.as_bytes());
    if language != Language::Python || !text.contains("lazy") || !mentions_lazy_import(text) {
        return Cow::Borrowed(original);
    }
    let positions = lazy_keyword_positions(text);
    if positions.is_empty() {
        return Cow::Borrowed(original);
    }
    Cow::Owned(blank_lazy_keywords(text.as_bytes(), &positions))
}

fn mentions_lazy_import(text: &str) -> bool {
    LAZY_IMPORT_PATTERN
        .as_ref()
        .is_some_and(|pattern| pattern.is_match(text))
}

fn blank_lazy_keywords(bytes: &[u8], positions: &[usize]) -> Vec<u8> {
    let mut output = Vec::with_capacity(bytes.len());
    let mut cursor = 0;
    for &position in positions {
        output.extend_from_slice(bytes.get(cursor..position).unwrap_or_default());
        output.extend_from_slice(b"    ");
        cursor = position + LAZY_KEYWORD_WIDTH;
    }
    output.extend_from_slice(bytes.get(cursor..).unwrap_or_default());
    output
}

fn matching_open(bracket: u8) -> u8 {
    match bracket {
        b')' => b'(',
        b']' => b'[',
        _ => b'{',
    }
}
