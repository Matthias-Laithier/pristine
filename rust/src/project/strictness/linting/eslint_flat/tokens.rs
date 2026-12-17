//! Tokenizer for static ESLint flat-config analysis.

/// Lexical kind of a configuration token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenKind {
    Str,
    Dyn,
    Spread,
    Num,
    Id,
    Punct,
    Other,
}

/// One token with its decoded value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    pub kind: TokenKind,
    pub value: String,
}

impl Token {
    pub fn new(kind: TokenKind, value: impl Into<String>) -> Self {
        Self {
            kind,
            value: value.into(),
        }
    }

    pub fn punct(character: char) -> Self {
        Self::new(TokenKind::Punct, character.to_string())
    }

    pub fn is_punct(&self, character: char) -> bool {
        self.kind == TokenKind::Punct && self.value.chars().eq(std::iter::once(character))
    }

    pub fn is_id(&self, value: &str) -> bool {
        self.kind == TokenKind::Id && self.value == value
    }
}

pub const PUNCTUATION: &[char] = &['{', '}', '(', ')', '[', ']', ':', ',', '.', ';', '=', '?'];

const DECLARATION_KEYWORDS: &[&str] = &["const", "let", "var"];

pub fn is_declaration_keyword(value: &str) -> bool {
    DECLARATION_KEYWORDS.contains(&value)
}

const SPREAD: &str = "...";

fn default_alias(name: &str) -> Option<&'static str> {
    Some(match name {
        "tseslint" => "tseslint",
        "js" => "js",
        "eslint" => "js",
        "reactHooks" => "react-hooks",
        "jsxA11y" => "jsx-a11y",
        "reactRefresh" => "react-refresh",
        "prettier" => "prettier",
        "eslintConfigPrettier" => "prettier",
        "defineConfig" => "defineConfig",
        "globalIgnores" => "globalIgnores",
        _ => return None,
    })
}

fn package_role(package: &str) -> Option<&'static str> {
    Some(match package {
        "typescript-eslint" => "tseslint",
        "@eslint/js" => "js",
        "eslint-plugin-react-hooks" => "react-hooks",
        "eslint-plugin-jsx-a11y" => "jsx-a11y",
        "eslint-plugin-react-refresh" => "react-refresh",
        "eslint-config-prettier" | "eslint-config-prettier/flat" => "prettier",
        _ => return None,
    })
}

fn named_role(package: &str, name: &str) -> Option<&'static str> {
    Some(match (package, name) {
        ("eslint/config", "defineConfig") => "defineConfig",
        ("eslint/config", "globalIgnores") => "globalIgnores",
        ("typescript-eslint", "config") => "defineConfig",
        ("typescript-eslint", "configs") => "tseslint-configs",
        _ => return None,
    })
}

/// Tokenize a JavaScript configuration file.
pub fn tokenize(text: &str) -> Vec<Token> {
    let bytes = text.as_bytes();
    let mut tokens = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        let byte = bytes[index];
        if byte.is_ascii_whitespace() {
            index += 1;
            continue;
        }
        if byte == b'/' && index + 1 < bytes.len() && bytes[index + 1] == b'/' {
            index += 2;
            while index < bytes.len() && bytes[index] != b'\n' {
                index += 1;
            }
            continue;
        }
        if byte == b'/' && index + 1 < bytes.len() && bytes[index + 1] == b'*' {
            if let Some(end) = text[index + 2..].find("*/") {
                index = index + 2 + end + 2;
                continue;
            }
            tokens.push(Token::new(TokenKind::Other, "/"));
            index += 1;
            continue;
        }
        if byte == b'"' {
            match scan_quoted(bytes, index, b'"') {
                Some(end) => {
                    tokens.push(Token::new(TokenKind::Str, &text[index + 1..end - 1]));
                    index = end;
                }
                None => {
                    tokens.push(Token::new(TokenKind::Other, "\""));
                    index += 1;
                }
            }
            continue;
        }
        if byte == b'\'' {
            match scan_quoted(bytes, index, b'\'') {
                Some(end) => {
                    tokens.push(Token::new(TokenKind::Str, &text[index + 1..end - 1]));
                    index = end;
                }
                None => {
                    tokens.push(Token::new(TokenKind::Other, "'"));
                    index += 1;
                }
            }
            continue;
        }
        if byte == b'`' {
            if let Some(end) = scan_template(bytes, index, true) {
                tokens.push(Token::new(TokenKind::Str, &text[index + 1..end - 1]));
                index = end;
                continue;
            }
            if let Some(end) = scan_template(bytes, index, false) {
                tokens.push(Token::new(TokenKind::Dyn, &text[index..end]));
                index = end;
                continue;
            }
            tokens.push(Token::new(TokenKind::Other, "`"));
            index += 1;
            continue;
        }
        if byte == b'=' && index + 1 < bytes.len() && bytes[index + 1] == b'>' {
            tokens.push(Token::new(TokenKind::Dyn, "=>"));
            index += 2;
            continue;
        }
        if byte == b'.' && text[index..].starts_with(SPREAD) {
            tokens.push(Token::new(TokenKind::Spread, SPREAD));
            index += 3;
            continue;
        }
        if byte.is_ascii_digit() {
            let mut end = index;
            while end < bytes.len() && bytes[end].is_ascii_digit() {
                end += 1;
            }
            if end + 1 < bytes.len() && bytes[end] == b'.' && bytes[end + 1].is_ascii_digit() {
                end += 1;
                while end < bytes.len() && bytes[end].is_ascii_digit() {
                    end += 1;
                }
            }
            tokens.push(Token::new(TokenKind::Num, &text[index..end]));
            index = end;
            continue;
        }
        if is_identifier_start(byte) {
            let mut end = index + 1;
            while end < bytes.len() && is_identifier_continue(bytes[end]) {
                end += 1;
            }
            tokens.push(Token::new(TokenKind::Id, &text[index..end]));
            index = end;
            continue;
        }
        let character = text[index..].chars().next().unwrap_or('\0');
        if PUNCTUATION.contains(&character) {
            tokens.push(Token::punct(character));
        } else {
            tokens.push(Token::new(TokenKind::Other, character.to_string()));
        }
        index += character.len_utf8();
    }
    tokens
}

fn is_identifier_start(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || byte == b'_' || byte == b'$'
}

fn is_identifier_continue(byte: u8) -> bool {
    is_identifier_start(byte) || byte.is_ascii_digit()
}

fn scan_quoted(bytes: &[u8], start: usize, quote: u8) -> Option<usize> {
    let mut index = start + 1;
    while index < bytes.len() {
        match bytes[index] {
            b'\\' => {
                if index + 1 >= bytes.len() || bytes[index + 1] == b'\n' {
                    return None;
                }
                index += 2;
            }
            b'\n' => return None,
            byte if byte == quote => return Some(index + 1),
            _ => index += 1,
        }
    }
    None
}

fn scan_template(bytes: &[u8], start: usize, literal_only: bool) -> Option<usize> {
    let mut index = start + 1;
    while index < bytes.len() {
        let byte = bytes[index];
        if byte == b'`' {
            return Some(index + 1);
        }
        if byte == b'\\' {
            if literal_only || index + 1 >= bytes.len() || bytes[index + 1] == b'\n' {
                return None;
            }
            index += 2;
            continue;
        }
        if literal_only && byte == b'$' {
            return None;
        }
        index += 1;
    }
    None
}

type AliasBinding = (String, Option<&'static str>);

fn named_import_bindings(tokens: &[Token], start: usize, end: usize, package: &str) -> Vec<AliasBinding> {
    let mut bindings = Vec::new();
    let mut position = start;
    while position < end {
        if tokens[position].kind != TokenKind::Id {
            position += 1;
            continue;
        }
        let has_alias =
            position + 2 < end && tokens[position + 1].is_id("as") && tokens[position + 2].kind == TokenKind::Id;
        let local = if has_alias {
            tokens[position + 2].value.clone()
        } else {
            tokens[position].value.clone()
        };
        bindings.push((local, named_role(package, &tokens[position].value)));
        position += if has_alias { 3 } else { 1 };
    }
    bindings
}

fn read_named_import(tokens: &[Token], index: usize, limit: usize) -> (usize, Vec<AliasBinding>) {
    let end = (index..limit)
        .find(|position| tokens[*position].is_punct('}'))
        .unwrap_or(limit);
    if end + 2 < limit && tokens[end + 1].is_id("from") && tokens[end + 2].kind == TokenKind::Str {
        return (
            end + 3,
            named_import_bindings(tokens, index, end, &tokens[end + 2].value),
        );
    }
    (end + 1, Vec::new())
}

fn read_import(tokens: &[Token], index: usize, limit: usize) -> (usize, Vec<AliasBinding>) {
    if index >= limit {
        return (index, Vec::new());
    }
    if tokens[index].is_id("type") {
        return (index + 1, Vec::new());
    }
    if index + 3 <= limit
        && tokens[index].kind == TokenKind::Id
        && tokens[index + 1].is_id("from")
        && tokens[index + 2].kind == TokenKind::Str
    {
        return (
            index + 3,
            vec![(tokens[index].value.clone(), package_role(&tokens[index + 2].value))],
        );
    }
    if index + 5 <= limit
        && tokens[index].kind == TokenKind::Other
        && tokens[index].value == "*"
        && tokens[index + 1].is_id("as")
        && tokens[index + 2].kind == TokenKind::Id
        && tokens[index + 3].is_id("from")
        && tokens[index + 4].kind == TokenKind::Str
    {
        return (
            index + 5,
            vec![(tokens[index + 2].value.clone(), package_role(&tokens[index + 4].value))],
        );
    }
    if tokens[index].is_punct('{') {
        return read_named_import(tokens, index + 1, limit);
    }
    (index, Vec::new())
}

fn read_require(tokens: &[Token], index: usize, limit: usize) -> (usize, Vec<AliasBinding>) {
    if index + 6 <= limit
        && tokens[index].kind == TokenKind::Id
        && tokens[index + 1].is_punct('=')
        && tokens[index + 2].is_id("require")
        && tokens[index + 3].is_punct('(')
        && tokens[index + 4].kind == TokenKind::Str
        && tokens[index + 5].is_punct(')')
    {
        return (
            index + 6,
            vec![(tokens[index].value.clone(), package_role(&tokens[index + 4].value))],
        );
    }
    (index, Vec::new())
}

fn apply_bindings(aliases: &mut std::collections::BTreeMap<String, &'static str>, bindings: &[AliasBinding]) {
    for (local, role) in bindings {
        match role {
            Some(role) => {
                aliases.insert(local.clone(), *role);
            }
            None => {
                aliases.remove(local);
            }
        }
    }
}

/// Extract local alias to role bindings from the module preamble.
pub fn extract_aliases(tokens: &[Token], limit: usize) -> std::collections::BTreeMap<String, &'static str> {
    let mut aliases: std::collections::BTreeMap<String, &'static str> = std::collections::BTreeMap::new();
    for name in [
        "tseslint",
        "js",
        "eslint",
        "reactHooks",
        "jsxA11y",
        "reactRefresh",
        "prettier",
        "eslintConfigPrettier",
        "defineConfig",
        "globalIgnores",
    ] {
        if let Some(role) = default_alias(name) {
            aliases.insert(name.to_string(), role);
        }
    }
    let mut index = 0;
    while index < limit {
        let token = &tokens[index];
        let (next, bindings) = if token.is_id("import") {
            read_import(tokens, index + 1, limit)
        } else if token.kind == TokenKind::Id && is_declaration_keyword(&token.value) {
            read_require(tokens, index + 1, limit)
        } else {
            (index + 1, Vec::new())
        };
        if !bindings.is_empty() {
            apply_bindings(&mut aliases, &bindings);
        }
        index = next;
    }
    aliases
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokenizes_imports_and_presets() {
        let tokens =
            tokenize("import tseslint from 'typescript-eslint';\nexport default tseslint.configs.strictTypeChecked;");
        assert!(tokens.iter().any(|token| token.is_id("import")));
        assert!(tokens.iter().any(|token| token.value == "typescript-eslint"));
        assert!(tokens.iter().any(|token| token.is_punct('.')));
    }

    #[test]
    fn aliases_follow_default_and_named_imports() {
        let tokens = tokenize(
            "import { defineConfig } from 'eslint/config';\nimport ts from 'typescript-eslint';\nconst cfg = require('eslint-plugin-react-hooks');",
        );
        let aliases = extract_aliases(&tokens, tokens.len());
        assert_eq!(aliases.get("defineConfig"), Some(&"defineConfig"));
        assert_eq!(aliases.get("ts"), Some(&"tseslint"));
        assert_eq!(aliases.get("cfg"), Some(&"react-hooks"));
    }

    #[test]
    fn template_literals_are_dynamic_unless_plain() {
        let tokens = tokenize("const a = `plain`; const b = `x${y}`;");
        assert!(
            tokens
                .iter()
                .any(|token| token.kind == TokenKind::Str && token.value == "plain")
        );
        assert!(tokens.iter().any(|token| token.kind == TokenKind::Dyn));
    }
}
