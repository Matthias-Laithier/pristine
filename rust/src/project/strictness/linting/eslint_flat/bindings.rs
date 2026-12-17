//! Structural helpers for the ESLint flat-config parser.

use crate::project::strictness::linting::eslint_flat::tokens::{Token, TokenKind};

const TRAILING_KEYWORDS: &[&str] = &["as", "satisfies"];
const BROAD_ESLINT_FILES: &[&str] = &[
    "*",
    "**",
    "**/*.ts",
    "**/*.tsx",
    "**/*.{ts,tsx}",
    "**/*.{js,jsx,ts,tsx}",
    "src/**",
    "src/**/*.ts",
    "src/**/*.tsx",
    "app/**",
    "app/**/*.ts",
    "app/**/*.tsx",
];
const CLOSE_BY_OPEN: &[(char, char)] = &[('{', '}'), ('[', ']'), ('(', ')')];

/// Close character paired with an opening character.
pub fn close_by_open(character: char) -> Option<char> {
    CLOSE_BY_OPEN
        .iter()
        .find(|(open, _)| *open == character)
        .map(|(_, close)| *close)
}

fn in_trailing_keywords(value: &str) -> bool {
    TRAILING_KEYWORDS.contains(&value)
}

/// A `files` filter is narrow unless it whitelists a broad source pattern.
pub fn is_narrow_files_filter(tokens: &[Token], start: usize, end: usize) -> bool {
    let values: Vec<&str> = tokens[start..end]
        .iter()
        .filter(|token| token.kind == TokenKind::Str)
        .map(|token| token.value.as_str())
        .collect();
    !(values.iter().any(|value| BROAD_ESLINT_FILES.contains(value)))
}

/// Decode a literal scalar token used in rules or linter options.
pub fn scalar_literal(token: &Token) -> Option<serde_json::Value> {
    match token.kind {
        TokenKind::Str => Some(serde_json::Value::String(token.value.clone())),
        TokenKind::Num => match token.value.as_str() {
            "0" => Some(serde_json::Value::from(0)),
            "1" => Some(serde_json::Value::from(1)),
            "2" => Some(serde_json::Value::from(2)),
            _ => None,
        },
        TokenKind::Id => match token.value.as_str() {
            "true" => Some(serde_json::Value::Bool(true)),
            "false" => Some(serde_json::Value::Bool(false)),
            _ => None,
        },
        _ => None,
    }
}

/// Skip a balanced container starting at `index`, returning the position after it.
pub fn skip_balanced_end(tokens: &[Token], index: usize, open_char: char) -> Option<usize> {
    let total = tokens.len();
    if index >= total || !tokens[index].is_punct(open_char) {
        return None;
    }
    let close_char = close_by_open(open_char)?;
    let mut depth = 1;
    let mut position = index + 1;
    while depth > 0 {
        if position >= total {
            return None;
        }
        let token = &tokens[position];
        position += 1;
        if token.is_punct(open_char) {
            depth += 1;
        } else if token.is_punct(close_char) {
            depth -= 1;
        }
    }
    Some(position)
}

/// Skip forward until a stop token, jumping over balanced containers.
pub fn skip_until_end(tokens: &[Token], index: usize, stops: &[Token]) -> Option<usize> {
    let mut position = index;
    let total = tokens.len();
    while position < total {
        let token = &tokens[position];
        if stops.contains(token) {
            return Some(position);
        }
        if token.kind == TokenKind::Punct {
            let character = token.value.chars().next()?;
            if close_by_open(character).is_some() {
                position = skip_balanced_end(tokens, position, character)?;
                continue;
            }
        }
        position += 1;
    }
    None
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

/// Read a member access chain such as `tseslint.configs.strictTypeChecked`.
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

/// True when the token can end an exported expression.
pub fn is_trailing_delimiter(token: Option<&Token>) -> bool {
    match token {
        None => true,
        Some(token) if token.is_punct(';') => true,
        Some(token) => token.kind == TokenKind::Id && in_trailing_keywords(&token.value),
    }
}

/// Locate `export default` or `module.exports =`, returning the statement span.
pub fn find_export_statement(tokens: &[Token]) -> Option<(usize, usize)> {
    let total = tokens.len();
    for (index, token) in tokens.iter().enumerate() {
        if token.is_id("export") && index + 1 < total && tokens[index + 1].is_id("default") {
            return Some((index, index + 2));
        }
        if token.is_id("module")
            && index + 4 <= total
            && tokens[index + 1].is_punct('.')
            && tokens[index + 2].is_id("exports")
            && tokens[index + 3].is_punct('=')
        {
            return Some((index, index + 4));
        }
    }
    None
}

fn binding_value_index(tokens: &[Token], index: usize, limit: usize) -> Option<usize> {
    if index >= limit {
        return None;
    }
    if tokens[index].is_punct('=') {
        return Some(index + 1);
    }
    if !tokens[index].is_punct(':') {
        return None;
    }
    for (offset, token) in tokens[index + 1..limit].iter().enumerate() {
        if token.is_punct('=') {
            return Some(index + offset + 2);
        }
        if token.is_punct(';') || token.is_id("export") {
            return None;
        }
    }
    None
}

/// Resolve `export default cfg` to the local declaration value when possible.
pub fn resolve_local_binding(tokens: &[Token], export_start: usize, export_value: usize) -> (usize, Option<usize>) {
    let after = tokens.get(export_value + 1);
    if export_value >= tokens.len() || tokens[export_value].kind != TokenKind::Id || !is_trailing_delimiter(after) {
        return (export_value, None);
    }
    let target = &tokens[export_value];
    let end = export_start.saturating_sub(2);
    for index in 0..end {
        if tokens[index].kind == TokenKind::Id
            && crate::project::strictness::linting::eslint_flat::tokens::is_declaration_keyword(&tokens[index].value)
            && tokens[index + 1] == *target
        {
            if let Some(value_index) = binding_value_index(tokens, index + 2, export_start) {
                return (value_index, Some(export_start));
            }
        }
    }
    (export_value, None)
}

fn skip_type_assertion(tokens: &[Token], position: usize, limit: usize) -> Option<usize> {
    let mut position = position;
    while position < limit && !tokens[position].is_punct(';') {
        if tokens[position].is_punct('(') || tokens[position].is_punct('=') {
            return None;
        }
        position += 1;
    }
    Some(position)
}

/// Validate the tokens following the config expression.
pub fn has_valid_tail(tokens: &[Token], index: usize, bound_end: Option<usize>) -> bool {
    let token = tokens.get(index);
    let Some(bound_end) = bound_end else {
        return is_trailing_delimiter(token);
    };
    let mut position = index;
    if index < bound_end && tokens[index].kind == TokenKind::Id && in_trailing_keywords(&tokens[index].value) {
        match skip_type_assertion(tokens, index + 1, bound_end) {
            Some(next) => position = next,
            None => return false,
        }
    }
    position == bound_end
        || (position + 1 == bound_end && tokens.get(position).is_some_and(|token| token.is_punct(';')))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::strictness::linting::eslint_flat::tokens::tokenize;

    #[test]
    fn member_chains_handle_brackets_and_dots() {
        let tokens = tokenize("tseslint.configs['recommended-latest']");
        let (parts, position) = read_member_chain(&tokens, 0).expect("chain");
        assert_eq!(parts, vec!["tseslint", "configs", "recommended-latest"]);
        assert_eq!(position, tokens.len());
    }

    #[test]
    fn exports_are_found_for_esm_and_cjs() {
        let tokens = tokenize("module.exports = tseslint.config();");
        assert_eq!(find_export_statement(&tokens), Some((0, 4)));
        let tokens = tokenize("export default [];");
        assert_eq!(find_export_statement(&tokens), Some((0, 2)));
    }

    #[test]
    fn local_binding_resolves_typed_declarations() {
        let tokens = tokenize("const cfg: Linter.Config[] = [...a];\nexport default cfg");
        let (start, bound) = resolve_local_binding(&tokens, 14, 16);
        assert_eq!(start, 9);
        assert_eq!(bound, Some(14));
    }
}
