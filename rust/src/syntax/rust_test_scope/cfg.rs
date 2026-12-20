use super::lexer::{Lexer, Token};

const MAX_CFG_DEPTH: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tri {
    True,
    False,
    Unknown,
}

impl Tri {
    fn invert(self) -> Self {
        match self {
            Self::True => Self::False,
            Self::False => Self::True,
            Self::Unknown => Self::Unknown,
        }
    }

    fn and(self, other: Self) -> Self {
        match (self, other) {
            (Self::False, _) | (_, Self::False) => Self::False,
            (Self::True, Self::True) => Self::True,
            _ => Self::Unknown,
        }
    }

    fn or(self, other: Self) -> Self {
        match (self, other) {
            (Self::True, _) | (_, Self::True) => Self::True,
            (Self::False, Self::False) => Self::False,
            _ => Self::Unknown,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CfgTruth {
    when_prod: Tri,
    when_test: Tri,
}

impl CfgTruth {
    const TEST: Self = Self {
        when_prod: Tri::False,
        when_test: Tri::True,
    };
    const OTHER: Self = Self {
        when_prod: Tri::Unknown,
        when_test: Tri::Unknown,
    };
    const ALWAYS_TRUE: Self = Self {
        when_prod: Tri::True,
        when_test: Tri::True,
    };
    const ALWAYS_FALSE: Self = Self {
        when_prod: Tri::False,
        when_test: Tri::False,
    };

    fn invert(self) -> Self {
        Self {
            when_prod: self.when_prod.invert(),
            when_test: self.when_test.invert(),
        }
    }

    fn and(self, other: Self) -> Self {
        Self {
            when_prod: self.when_prod.and(other.when_prod),
            when_test: self.when_test.and(other.when_test),
        }
    }

    fn or(self, other: Self) -> Self {
        Self {
            when_prod: self.when_prod.or(other.when_prod),
            when_test: self.when_test.or(other.when_test),
        }
    }

    fn is_test_only(self) -> bool {
        self.when_prod == Tri::False && self.when_test != Tri::False
    }
}

pub(super) fn parse_path<'a>(lexer: &mut Lexer<'a>) -> Option<(&'a str, &'a str, usize)> {
    if lexer.peek_token() == Some(Token::ColonColon) {
        lexer.next_token();
    }
    let Token::Ident(first) = lexer.next_token()? else {
        return None;
    };
    let mut last = first;
    let mut segments = 1usize;
    while lexer.peek_token() == Some(Token::ColonColon) {
        lexer.next_token();
        let Token::Ident(segment) = lexer.next_token()? else {
            return None;
        };
        last = segment;
        segments += 1;
    }
    Some((first, last, segments))
}

fn parse_cfg_predicate(lexer: &mut Lexer<'_>, depth: usize) -> Option<CfgTruth> {
    if depth >= MAX_CFG_DEPTH {
        return None;
    }
    let (name, _, segments) = parse_path(lexer)?;
    match lexer.peek_token() {
        Some(Token::LParen) if segments == 1 && name == "all" => parse_cfg_list(lexer, depth + 1, true),
        Some(Token::LParen) if segments == 1 && name == "any" => parse_cfg_list(lexer, depth + 1, false),
        Some(Token::LParen) if segments == 1 && name == "not" => parse_cfg_not(lexer, depth + 1),
        Some(Token::LParen) => skip_balanced_parens(lexer).then_some(CfgTruth::OTHER),
        Some(Token::Eq) => skip_cfg_value(lexer).then_some(CfgTruth::OTHER),
        _ if segments == 1 => Some(atom_truth(name)),
        _ => Some(CfgTruth::OTHER),
    }
}

fn atom_truth(name: &str) -> CfgTruth {
    match name {
        "test" => CfgTruth::TEST,
        "true" => CfgTruth::ALWAYS_TRUE,
        "false" => CfgTruth::ALWAYS_FALSE,
        _ => CfgTruth::OTHER,
    }
}

fn parse_cfg_list(lexer: &mut Lexer<'_>, depth: usize, is_all: bool) -> Option<CfgTruth> {
    if lexer.next_token()? != Token::LParen {
        return None;
    }
    let mut acc = if is_all {
        CfgTruth::ALWAYS_TRUE
    } else {
        CfgTruth::ALWAYS_FALSE
    };
    while lexer.peek_token() != Some(Token::RParen) {
        let item = parse_cfg_predicate(lexer, depth)?;
        acc = if is_all { acc.and(item) } else { acc.or(item) };
        if lexer.peek_token() == Some(Token::Comma) {
            lexer.next_token();
            continue;
        }
        break;
    }
    (lexer.next_token()? == Token::RParen).then_some(acc)
}

fn parse_cfg_not(lexer: &mut Lexer<'_>, depth: usize) -> Option<CfgTruth> {
    if lexer.next_token()? != Token::LParen {
        return None;
    }
    let inner = parse_cfg_predicate(lexer, depth)?;
    if lexer.peek_token() == Some(Token::Comma) {
        lexer.next_token();
    }
    (lexer.next_token()? == Token::RParen).then(|| inner.invert())
}

fn skip_cfg_value(lexer: &mut Lexer<'_>) -> bool {
    if lexer.next_token() != Some(Token::Eq) {
        return false;
    }
    matches!(lexer.next_token(), Some(Token::Literal | Token::Ident(_)))
}

fn skip_balanced_parens(lexer: &mut Lexer<'_>) -> bool {
    if lexer.next_token() != Some(Token::LParen) {
        return false;
    }
    let mut depth = 1usize;
    while depth > 0 {
        match lexer.next_token() {
            Some(Token::LParen) => depth += 1,
            Some(Token::RParen) => depth -= 1,
            Some(_) => {}
            None => return false,
        }
    }
    true
}

pub(super) fn eval_cfg_attribute_body(lexer: &mut Lexer<'_>) -> Option<bool> {
    if lexer.next_token()? != Token::LParen {
        return None;
    }
    let truth = parse_cfg_predicate(lexer, 0)?;
    if lexer.peek_token() == Some(Token::Comma) {
        lexer.next_token();
    }
    if lexer.next_token()? != Token::RParen || lexer.next_token()? != Token::RBracket {
        return None;
    }
    Some(truth.is_test_only())
}
