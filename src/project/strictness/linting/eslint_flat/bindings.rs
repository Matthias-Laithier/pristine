use serde_json::Value;

use crate::project::strictness::linting::eslint_flat::tokens::{Token, TokenKind};

mod exports;

pub use exports::{find_export_statement, has_valid_tail, is_trailing_delimiter, resolve_local_binding};

const BROAD_ESLINT_FILES: &str = "* ** **/*.ts **/*.tsx **/*.{ts,tsx} **/*.{js,jsx,ts,tsx} src/** src/**/*.ts src/**/*.tsx app/** app/**/*.ts app/**/*.tsx";
pub fn close_by_open(character: char) -> Option<char> {
    match character {
        '{' => Some('}'),
        '[' => Some(']'),
        '(' => Some(')'),
        _ => None,
    }
}
pub fn skip_balanced_end(tokens: &[Token], index: usize, open_char: char) -> Option<usize> {
    if index >= tokens.len() || !tokens[index].is_punct(open_char) {
        return None;
    }
    let close_char = close_by_open(open_char)?;
    let mut depth = 1;
    let mut position = index + 1;
    while depth > 0 {
        let token = tokens.get(position)?;
        position += 1;
        if token.is_punct(open_char) {
            depth += 1;
        } else if token.is_punct(close_char) {
            depth -= 1;
        }
    }
    Some(position)
}
fn opening_character(token: &Token) -> Option<char> {
    if token.kind != TokenKind::Punct {
        return None;
    }
    let character = token.value.chars().next()?;
    close_by_open(character).map(|_| character)
}
pub fn skip_until_end(tokens: &[Token], index: usize, stops: &[Token]) -> Option<usize> {
    let mut position = index;
    while position < tokens.len() {
        let token = &tokens[position];
        if stops.contains(token) {
            return Some(position);
        }
        if let Some(character) = opening_character(token) {
            position = skip_balanced_end(tokens, position, character)?;
            continue;
        }
        position += 1;
    }
    None
}
pub fn is_narrow_files_filter(tokens: &[Token], start: usize, end: usize) -> bool {
    let values: Vec<&str> = tokens[start..end]
        .iter()
        .filter(|token| token.kind == TokenKind::Str)
        .map(|token| token.value.as_str())
        .collect();
    !values
        .iter()
        .any(|value| BROAD_ESLINT_FILES.split_whitespace().any(|broad| broad == *value))
}
pub fn scalar_literal(token: &Token) -> Option<Value> {
    match token.kind {
        TokenKind::Str => Some(Value::String(token.value.clone())),
        TokenKind::Num => match token.value.as_str() {
            "0" | "1" | "2" => token.value.parse::<u64>().ok().map(Value::from),
            _ => None,
        },
        TokenKind::Id => match token.value.as_str() {
            "true" | "false" => Some(Value::Bool(token.value == "true")),
            _ => None,
        },
        _ => None,
    }
}
enum MemberStep {
    NotMember,
    Invalid,
    Step(String, usize),
}
fn member_step(tokens: &[Token], position: usize) -> MemberStep {
    let total = tokens.len();
    let current = &tokens[position];
    let next = tokens.get(position + 1);
    if current.is_punct('.') && next.is_some_and(|token| token.kind == TokenKind::Id) {
        return MemberStep::Step(next.map(|token| token.value.clone()).unwrap_or_default(), position + 2);
    }
    if !current.is_punct('[') || next.is_none_or(|token| token.kind != TokenKind::Str) {
        return MemberStep::NotMember;
    }
    if position + 2 >= total || !tokens[position + 2].is_punct(']') {
        return MemberStep::Invalid;
    }
    MemberStep::Step(next.map(|token| token.value.clone()).unwrap_or_default(), position + 3)
}
pub fn read_member_chain(tokens: &[Token], index: usize) -> Option<(Vec<String>, usize)> {
    if index >= tokens.len() || tokens[index].kind != TokenKind::Id {
        return None;
    }
    let mut parts = vec![tokens[index].value.clone()];
    let mut position = index + 1;
    while position < tokens.len() {
        match member_step(tokens, position) {
            MemberStep::NotMember => break,
            MemberStep::Invalid => return None,
            MemberStep::Step(part, next) => {
                parts.push(part);
                position = next;
            }
        }
    }
    Some((parts, position))
}
