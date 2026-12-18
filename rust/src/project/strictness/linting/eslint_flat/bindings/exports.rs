use crate::project::strictness::linting::eslint_flat::tokens::{Token, TokenKind, is_declaration_keyword};

const TRAILING_KEYWORDS: &[&str] = &["as", "satisfies"];
fn in_trailing_keywords(value: &str) -> bool {
    TRAILING_KEYWORDS.contains(&value)
}
pub fn is_trailing_delimiter(token: Option<&Token>) -> bool {
    match token {
        None => true,
        Some(token) if token.is_punct(';') => true,
        Some(token) => token.kind == TokenKind::Id && in_trailing_keywords(&token.value),
    }
}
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
fn declaration_value(tokens: &[Token], index: usize, target: &Token, export_start: usize) -> Option<usize> {
    if tokens[index].kind != TokenKind::Id
        || !is_declaration_keyword(&tokens[index].value)
        || tokens[index + 1] != *target
    {
        return None;
    }
    binding_value_index(tokens, index + 2, export_start)
}
pub fn resolve_local_binding(tokens: &[Token], export_start: usize, export_value: usize) -> (usize, Option<usize>) {
    let after = tokens.get(export_value + 1);
    if export_value >= tokens.len() || tokens[export_value].kind != TokenKind::Id || !is_trailing_delimiter(after) {
        return (export_value, None);
    }
    let target = &tokens[export_value];
    let end = export_start.saturating_sub(2);
    for index in 0..end {
        if let Some(value_index) = declaration_value(tokens, index, target, export_start) {
            return (value_index, Some(export_start));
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
    use crate::project::strictness::linting::eslint_flat::bindings::read_member_chain;
    use crate::project::strictness::linting::eslint_flat::tokens::tokenize;

    use super::{find_export_statement, resolve_local_binding};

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
