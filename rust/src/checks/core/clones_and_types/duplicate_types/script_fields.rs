use std::collections::BTreeSet;
use std::sync::LazyLock;

use regex::Regex;

const WHITESPACE: &[char] = &[' ', '\t', '\r', '\n'];
const CONTINUATION_PREVIOUS: &[char] = &[':', '|', '&', '='];
const CONTINUATION_NEXT: &[char] = &['|', '&', '?', ':'];

static FIELD: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\A[A-Za-z_$][\w$]*").ok());

pub(super) fn skip_ws(text: &str, mut position: usize) -> usize {
    while text
        .as_bytes()
        .get(position)
        .is_some_and(|byte| WHITESPACE.contains(&(*byte as char)))
    {
        position += 1;
    }
    position
}

fn skip_chars(text: &str, mut position: usize, chars: &[u8]) -> usize {
    while text.as_bytes().get(position).is_some_and(|byte| chars.contains(byte)) {
        position += 1;
    }
    position
}

fn depth_slot(character: char, opening: bool) -> Option<usize> {
    match (character, opening) {
        ('{', true) | ('}', false) => Some(0),
        ('(', true) | (')', false) => Some(1),
        ('[', true) | (']', false) => Some(2),
        ('<', true) | ('>', false) => Some(3),
        _ => None,
    }
}

fn advance_plain(body: &str, position: usize, last: &mut char, character: char) -> (usize, bool) {
    if matches!(character, ';' | ',') {
        *last = character;
        return (position + 1, true);
    }
    if character == '\n' {
        let next = skip_ws(body, position + 1);
        let continuation = CONTINUATION_PREVIOUS.contains(last)
            || body
                .as_bytes()
                .get(next)
                .is_some_and(|byte| CONTINUATION_NEXT.contains(&(*byte as char)));
        return (position + 1, !continuation);
    }
    if !character.is_whitespace() {
        *last = character;
    }
    (position + character.len_utf8(), false)
}

fn advance_type(body: &str, position: usize, depths: &mut [usize; 4], last: &mut char) -> (usize, bool) {
    if body.as_bytes()[position..].starts_with(b"=>") {
        *last = '>';
        return (position + 2, false);
    }
    let Some(character) = body[position..].chars().next() else {
        return (body.len(), false);
    };
    let opening = depth_slot(character, true);
    let Some(slot) = opening.or_else(|| depth_slot(character, false)) else {
        let at_top = depths.iter().all(|depth| *depth == 0);
        return if at_top {
            advance_plain(body, position, last, character)
        } else {
            if !character.is_whitespace() {
                *last = character;
            }
            (position + character.len_utf8(), false)
        };
    };
    depths[slot] = if opening.is_some() {
        depths[slot] + 1
    } else {
        depths[slot].saturating_sub(1)
    };
    *last = character;
    (position + character.len_utf8(), false)
}

fn read_field(body: &str, position: usize, fields: &mut BTreeSet<String>, field: &Regex) -> (usize, bool, bool) {
    let Some(found) = field.find(&body[position..]).filter(|found| found.start() == 0) else {
        return (position, false, false);
    };
    let identifier = found.as_str();
    let end = position + found.end();
    let spaced = body
        .as_bytes()
        .get(end)
        .is_some_and(|byte| WHITESPACE.contains(&(*byte as char)));
    if identifier == "readonly" && spaced {
        return (skip_ws(body, end), true, false);
    }
    if identifier == "new" && body.as_bytes().get(end).is_some_and(|byte| b" \t\r\n(<".contains(byte)) {
        return (end, false, false);
    }
    let colon = skip_ws(body, skip_optional(body, skip_ws(body, end)));
    if body.as_bytes().get(colon) == Some(&b':') {
        fields.insert(identifier.to_string());
        return (colon + 1, false, true);
    }
    (end, false, false)
}

fn skip_optional(body: &str, position: usize) -> usize {
    if body.as_bytes().get(position) == Some(&b'?') {
        return position + 1;
    }
    position
}

struct Scanner<'a> {
    body: &'a str,
    fields: BTreeSet<String>,
    depths: [usize; 4],
    expecting: bool,
    last: char,
    position: usize,
}

impl Scanner<'_> {
    fn step(&mut self, field: &Regex) {
        if !self.expecting || self.depths.iter().any(|depth| *depth > 0) {
            (self.position, self.expecting) = advance_type(self.body, self.position, &mut self.depths, &mut self.last);
            return;
        }
        self.position = skip_chars(self.body, self.position, b" \t\r\n;,");
        match self.body.as_bytes().get(self.position) {
            None => {}
            Some(b'(' | b'[' | b'<') => self.expecting = false,
            Some(_) => {
                let (next, expecting, found) = read_field(self.body, self.position, &mut self.fields, field);
                (self.position, self.expecting) = (next, expecting);
                if found {
                    self.last = ':';
                }
            }
        }
    }
}

pub(super) fn body_fields(body: &str) -> BTreeSet<String> {
    let Some(field) = FIELD.as_ref() else {
        return BTreeSet::new();
    };
    let mut scanner = Scanner {
        body,
        fields: BTreeSet::new(),
        depths: [0; 4],
        expecting: true,
        last: ' ',
        position: 0,
    };
    while scanner.position < body.len() {
        scanner.step(field);
    }
    scanner.fields
}
