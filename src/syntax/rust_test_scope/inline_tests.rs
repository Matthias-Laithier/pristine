use super::attributes::{TEST_MACRO_NAMES, header_after_hash, is_cfg_path, is_test_fn, may_mention_test};
use super::cfg::eval_cfg_attribute_body;
use super::lexer::{Lexer, Token};

fn is_open_delim(token: Token<'_>) -> bool {
    matches!(token, Token::LParen | Token::LBracket | Token::LBrace)
}

fn is_close_delim(token: Token<'_>) -> bool {
    matches!(token, Token::RParen | Token::RBracket | Token::RBrace)
}

fn skip_delimited(lexer: &mut Lexer<'_>) {
    let mut depth = 1usize;
    while depth > 0 {
        match lexer.next_token() {
            Some(token) if is_open_delim(token) => depth += 1,
            Some(token) if is_close_delim(token) => depth -= 1,
            Some(_) => {}
            None => return,
        }
    }
}

fn skip_leading_outer_attrs(lexer: &mut Lexer<'_>) {
    while lexer.peek_token() == Some(Token::Hash) {
        let mut probe = *lexer;
        probe.next_token();
        if probe.next_token() != Some(Token::LBracket) {
            return;
        }
        skip_delimited(&mut probe);
        *lexer = probe;
    }
}

fn skip_visibility(lexer: &mut Lexer<'_>) {
    if lexer.peek_token() != Some(Token::Ident("pub")) {
        return;
    }
    lexer.next_token();
    if lexer.peek_token() == Some(Token::LParen) {
        lexer.next_token();
        skip_delimited(lexer);
    }
}

fn is_external_helper_mod(lexer: &mut Lexer<'_>) -> bool {
    lexer.next_token();
    matches!(lexer.next_token(), Some(Token::Ident(name)) if name != "tests")
        && lexer.next_token() == Some(Token::Semicolon)
}

fn is_non_test_cfg_target(mut lexer: Lexer<'_>) -> bool {
    skip_leading_outer_attrs(&mut lexer);
    skip_visibility(&mut lexer);
    match lexer.peek_token() {
        Some(Token::Ident("use" | "static" | "type")) => true,
        Some(Token::Ident("const")) => !is_fn_after_qualifiers(lexer),
        Some(Token::Ident("mod")) => is_external_helper_mod(&mut lexer),
        _ => false,
    }
}

fn skip_fn_qualifier(word: &str, lexer: &mut Lexer<'_>) -> bool {
    if matches!(word, "default" | "const" | "async" | "unsafe") {
        lexer.next_token();
        return true;
    }
    if word != "extern" {
        return false;
    }
    lexer.next_token();
    if lexer.peek_token() == Some(Token::Literal) {
        lexer.next_token();
    }
    true
}

fn is_fn_after_qualifiers(mut lexer: Lexer<'_>) -> bool {
    while let Some(Token::Ident(word)) = lexer.peek_token() {
        if word == "fn" {
            return true;
        }
        if !skip_fn_qualifier(word, &mut lexer) {
            return false;
        }
    }
    false
}

fn is_followed_by_fn(mut lexer: Lexer<'_>) -> bool {
    skip_leading_outer_attrs(&mut lexer);
    skip_visibility(&mut lexer);
    is_fn_after_qualifiers(lexer)
}

fn matches_attribute_after_hash(lexer: &mut Lexer<'_>) -> bool {
    let mut probe = *lexer;
    let Some(header) = header_after_hash(&mut probe) else {
        return false;
    };
    if is_cfg_path(&header) {
        let matched = eval_cfg_attribute_body(&mut probe) == Some(true);
        *lexer = probe;
        return matched && (header.is_inner || !is_non_test_cfg_target(*lexer));
    }
    let fn_attr = is_test_fn(&header, &mut probe);
    skip_delimited(&mut probe);
    *lexer = probe;
    fn_attr && is_followed_by_fn(*lexer)
}

fn skip_next_delimited(lexer: &mut Lexer<'_>) {
    if lexer.peek_token().is_some_and(is_open_delim) {
        lexer.next_token();
        skip_delimited(lexer);
    }
}

fn handle_ident<'a>(first: &'a str, lexer: &mut Lexer<'a>) -> bool {
    let mut last = first;
    let mut segments = 1usize;
    while lexer.peek_token() == Some(Token::ColonColon) {
        lexer.next_token();
        let Some(Token::Ident(segment)) = lexer.next_token() else {
            return false;
        };
        last = segment;
        segments += 1;
    }
    if lexer.peek_token() != Some(Token::Bang) {
        return false;
    }
    lexer.next_token();
    if segments == 1 && first == "macro_rules" {
        if matches!(lexer.peek_token(), Some(Token::Ident(_))) {
            lexer.next_token();
        }
        skip_next_delimited(lexer);
        return false;
    }
    if matches!(last, "quote" | "quote_spanned" | "parse_quote" | "parse_quote_spanned") {
        skip_next_delimited(lexer);
        return false;
    }
    TEST_MACRO_NAMES.contains(&last) && lexer.peek_token().is_some_and(is_open_delim)
}

pub fn has_rust_inline_tests(source: &str) -> bool {
    if !may_mention_test(source) {
        return false;
    }
    let mut lexer = Lexer::new(source);
    while let Some(token) = lexer.next_token() {
        match token {
            Token::Hash if matches_attribute_after_hash(&mut lexer) => return true,
            Token::Ident(first) if handle_ident(first, &mut lexer) => return true,
            _ => {}
        }
    }
    false
}
