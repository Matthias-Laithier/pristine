use super::cfg::{eval_cfg_attribute_body, parse_path};
use super::lexer::{Lexer, Token};

pub(super) const TEST_MACRO_NAMES: &[&str] = &["proptest", "quickcheck"];

const TEST_ATTRIBUTE_NAMES: &[&str] = &[
    "test",
    "async_test",
    "traced_test",
    "wasm_bindgen_test",
    "rstest",
    "test_case",
    "test_matrix",
    "proptest",
    "quickcheck",
];

pub(super) struct ParsedAttr<'a> {
    pub(super) is_inner: bool,
    pub(super) first: &'a str,
    pub(super) last: &'a str,
    pub(super) segments: usize,
}

fn parse_attr_header<'a>(lexer: &mut Lexer<'a>) -> Option<ParsedAttr<'a>> {
    if lexer.next_token()? != Token::Hash {
        return None;
    }
    header_after_hash(lexer)
}

pub(super) fn header_after_hash<'a>(lexer: &mut Lexer<'a>) -> Option<ParsedAttr<'a>> {
    let is_inner = lexer.peek_token() == Some(Token::Bang);
    if is_inner {
        lexer.next_token();
    }
    if lexer.next_token()? != Token::LBracket {
        return None;
    }
    let (first, last, segments) = parse_path(lexer)?;
    Some(ParsedAttr {
        is_inner,
        first,
        last,
        segments,
    })
}

pub(super) fn is_cfg_path(attr: &ParsedAttr<'_>) -> bool {
    (attr.segments == 1 && attr.last == "cfg")
        || (attr.segments == 2 && matches!(attr.first, "core" | "std") && attr.last == "cfg")
}

pub(super) fn may_mention_test(text: &str) -> bool {
    text.contains("test") || text.contains("quickcheck")
}

fn eval_cfg_attribute(lexer: &mut Lexer<'_>) -> Option<bool> {
    eval_cfg_attribute_body(lexer).filter(|_| lexer.next_token().is_none())
}

pub fn is_rust_cfg_test_attribute(text: &str) -> bool {
    if !text.contains("cfg") || !text.contains("test") {
        return false;
    }
    let mut lexer = Lexer::new(text);
    let Some(header) = parse_attr_header(&mut lexer) else {
        return false;
    };
    is_cfg_path(&header) && eval_cfg_attribute(&mut lexer).unwrap_or(false)
}

pub(super) fn is_test_fn(header: &ParsedAttr<'_>, lexer: &mut Lexer<'_>) -> bool {
    !header.is_inner
        && TEST_ATTRIBUTE_NAMES.contains(&header.last)
        && matches!(lexer.peek_token(), Some(Token::RBracket | Token::LParen))
}

pub fn is_rust_test_fn_attribute(text: &str) -> bool {
    if !may_mention_test(text) {
        return false;
    }
    let mut lexer = Lexer::new(text);
    let Some(header) = parse_attr_header(&mut lexer) else {
        return false;
    };
    is_test_fn(&header, &mut lexer)
}

pub fn is_rust_test_attribute(text: &str) -> bool {
    if !may_mention_test(text) {
        return false;
    }
    let mut lexer = Lexer::new(text);
    let Some(header) = parse_attr_header(&mut lexer) else {
        return false;
    };
    if is_cfg_path(&header) {
        return eval_cfg_attribute(&mut lexer).unwrap_or(false);
    }
    is_test_fn(&header, &mut lexer)
}
