use std::collections::BTreeMap;

use crate::project::strictness::linting::eslint_flat::tokens::{Token, TokenKind, is_declaration_keyword};

type AliasBinding = (String, Option<&'static str>);
type Aliases = BTreeMap<String, &'static str>;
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
fn package_binding(local: &Token, package: &Token) -> Vec<AliasBinding> {
    vec![(local.value.clone(), package_role(&package.value))]
}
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
        let local_index = if has_alias { position + 2 } else { position };
        let local = tokens[local_index].value.clone();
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
        let package = &tokens[end + 2].value;
        return (end + 3, named_import_bindings(tokens, index, end, package));
    }
    (end + 1, Vec::new())
}
fn default_import(tokens: &[Token], index: usize, limit: usize) -> Option<(usize, Vec<AliasBinding>)> {
    if index + 3 <= limit
        && tokens[index].kind == TokenKind::Id
        && tokens[index + 1].is_id("from")
        && tokens[index + 2].kind == TokenKind::Str
    {
        return Some((index + 3, package_binding(&tokens[index], &tokens[index + 2])));
    }
    None
}
fn namespace_import(tokens: &[Token], index: usize, limit: usize) -> Option<(usize, Vec<AliasBinding>)> {
    if index + 5 <= limit
        && tokens[index].kind == TokenKind::Other
        && tokens[index].value == "*"
        && tokens[index + 1].is_id("as")
        && tokens[index + 2].kind == TokenKind::Id
        && tokens[index + 3].is_id("from")
        && tokens[index + 4].kind == TokenKind::Str
    {
        return Some((index + 5, package_binding(&tokens[index + 2], &tokens[index + 4])));
    }
    None
}
fn read_import(tokens: &[Token], index: usize, limit: usize) -> (usize, Vec<AliasBinding>) {
    if index >= limit {
        return (index, Vec::new());
    }
    if tokens[index].is_id("type") {
        return (index + 1, Vec::new());
    }
    if let Some(import) = default_import(tokens, index, limit).or_else(|| namespace_import(tokens, index, limit)) {
        return import;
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
        return (index + 6, package_binding(&tokens[index], &tokens[index + 4]));
    }
    (index, Vec::new())
}
fn apply_bindings(aliases: &mut Aliases, bindings: &[AliasBinding]) {
    for (local, role) in bindings {
        aliases.remove(local);
        if let Some(role) = role {
            aliases.insert(local.clone(), *role);
        }
    }
}
fn default_aliases() -> Aliases {
    Aliases::from([
        ("tseslint".to_string(), "tseslint"),
        ("js".to_string(), "js"),
        ("eslint".to_string(), "js"),
        ("reactHooks".to_string(), "react-hooks"),
        ("jsxA11y".to_string(), "jsx-a11y"),
        ("reactRefresh".to_string(), "react-refresh"),
        ("prettier".to_string(), "prettier"),
        ("eslintConfigPrettier".to_string(), "prettier"),
        ("defineConfig".to_string(), "defineConfig"),
        ("globalIgnores".to_string(), "globalIgnores"),
    ])
}
pub fn extract_aliases(tokens: &[Token], limit: usize) -> BTreeMap<String, &'static str> {
    let mut aliases = default_aliases();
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
    use crate::project::strictness::linting::eslint_flat::tokens::{TokenKind, extract_aliases, tokenize};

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
