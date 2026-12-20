use crate::syntax::rust_test_scope::lexer::{Lexer, Token};
use crate::syntax::{is_rust_cfg_test_attribute, is_rust_test_attribute};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ProdToken<'a> {
    ColonColon,
    Ident(&'a str),
    Other,
}

fn skip_balanced(lexer: &mut Lexer<'_>, open: Token<'_>, close: Token<'_>) {
    let mut depth = 1usize;
    while depth > 0 {
        let Some(token) = lexer.next_token() else {
            break;
        };
        if token == open {
            depth += 1;
        } else if token == close {
            depth -= 1;
        }
    }
}

fn skip_item(lexer: &mut Lexer<'_>, first: Token<'_>) {
    if first == Token::Semicolon {
        return;
    }
    if first == Token::LBrace {
        skip_balanced(lexer, Token::LBrace, Token::RBrace);
        return;
    }
    while let Some(token) = lexer.next_token() {
        if token == Token::Semicolon {
            break;
        }
        if token == Token::LBrace {
            skip_balanced(lexer, Token::LBrace, Token::RBrace);
            break;
        }
    }
}

fn consume_attribute(source: &str, lexer: &mut Lexer<'_>, hash_pos: usize, pending_test: &mut bool) -> bool {
    let saved = *lexer;
    let inner = lexer.peek_token() == Some(Token::Bang);
    if inner {
        lexer.next_token();
    }
    if lexer.next_token() != Some(Token::LBracket) {
        *lexer = saved;
        return false;
    }
    skip_balanced(lexer, Token::LBracket, Token::RBracket);
    let attr = &source[hash_pos..lexer.position()];
    if inner && is_rust_cfg_test_attribute(attr) {
        return true;
    }
    if !inner && (is_rust_cfg_test_attribute(attr) || is_rust_test_attribute(attr)) {
        *pending_test = true;
    }
    false
}

fn skip_inline_test_mod(lexer: &mut Lexer<'_>) -> bool {
    let saved = *lexer;
    let is_test =
        matches!(lexer.next_token(), Some(Token::Ident("test" | "tests"))) && lexer.next_token() == Some(Token::LBrace);
    if is_test {
        skip_balanced(lexer, Token::LBrace, Token::RBrace);
        return true;
    }
    *lexer = saved;
    false
}

fn push_prod<'a>(out: &mut Vec<ProdToken<'a>>, token: Token<'a>, brace_depth: &mut usize) {
    if token == Token::LBrace {
        *brace_depth += 1;
    } else if token == Token::RBrace {
        *brace_depth = brace_depth.saturating_sub(1);
    }
    out.push(match token {
        Token::ColonColon => ProdToken::ColonColon,
        Token::Ident(name) => ProdToken::Ident(name),
        _ => ProdToken::Other,
    });
}

fn handle_inner_cfg_test(lexer: &mut Lexer<'_>, brace_depth: &mut usize) -> bool {
    if *brace_depth == 0 {
        return true;
    }
    skip_balanced(lexer, Token::LBrace, Token::RBrace);
    *brace_depth -= 1;
    false
}

pub(super) fn production_tokens(source: &str) -> Vec<ProdToken<'_>> {
    let mut lexer = Lexer::new(source);
    let mut out = Vec::new();
    let mut pending_test = false;
    let mut brace_depth = 0usize;
    while let Some(token) = lexer.next_token() {
        let hash_pos = lexer.position().saturating_sub(1);
        let inner_test = token == Token::Hash && consume_attribute(source, &mut lexer, hash_pos, &mut pending_test);
        if inner_test && handle_inner_cfg_test(&mut lexer, &mut brace_depth) {
            return Vec::new();
        }
        if token == Token::Hash {
            continue;
        }
        if pending_test {
            pending_test = false;
            skip_item(&mut lexer, token);
            continue;
        }
        if token == Token::Ident("mod") && skip_inline_test_mod(&mut lexer) {
            continue;
        }
        push_prod(&mut out, token, &mut brace_depth);
    }
    out
}
