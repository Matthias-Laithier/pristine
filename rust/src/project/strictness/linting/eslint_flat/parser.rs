//! Parser for statically analysable ESLint flat configurations.

use serde_json::{Map, Value};

use crate::project::repository::loading::Project;
use crate::project::strictness::linting::eslint_configurations::classify_flat_preset;
use crate::project::strictness::linting::eslint_flat::bindings;
use crate::project::strictness::linting::eslint_flat::tokens::{Token, TokenKind, extract_aliases, tokenize};
use crate::project::strictness::strictness::UnverifiedConfigError;

pub const DYNAMIC_FLAT_CONFIG: &str = "uses dynamic flat configuration that pristine cannot statically verify";
const MAX_NESTING_DEPTH: usize = 64;
const DIRECTIVE_OPTION: &str = "reportUnusedDisableDirectives";

struct FlatParser {
    path: String,
    tokens: Vec<Token>,
    aliases: std::collections::BTreeMap<String, &'static str>,
    index: usize,
    bound_end: Option<usize>,
    depth: usize,
    extends: Vec<String>,
    rules: Map<String, Value>,
    linter_options: Map<String, Value>,
}

impl FlatParser {
    fn fail(&self) -> UnverifiedConfigError {
        UnverifiedConfigError::new(&self.path, format!("{} {DYNAMIC_FLAT_CONFIG}", self.path))
    }

    fn peek(&self, offset: usize) -> Option<&Token> {
        self.tokens.get(self.index + offset)
    }

    fn peek_is(&self, offset: usize, expected: &Token) -> bool {
        self.peek(offset) == Some(expected)
    }

    fn consume(&mut self, expected: &Token) -> Result<(), UnverifiedConfigError> {
        if self.peek(0) != Some(expected) {
            return Err(self.fail());
        }
        self.index += 1;
        Ok(())
    }

    fn read_key(&mut self) -> Result<String, UnverifiedConfigError> {
        let Some(token) = self.peek(0) else {
            return Err(self.fail());
        };
        if token.kind != TokenKind::Str && token.kind != TokenKind::Id {
            return Err(self.fail());
        }
        let key = token.value.clone();
        self.index += 1;
        self.consume(&Token::punct(':'))?;
        Ok(key)
    }

    fn read_member_chain(&mut self) -> Result<Vec<String>, UnverifiedConfigError> {
        let Some((parts, index)) = bindings::read_member_chain(&self.tokens, self.index) else {
            return Err(self.fail());
        };
        self.index = index;
        Ok(parts)
    }

    fn skip_until(&mut self, stops: &[Token]) -> Result<(), UnverifiedConfigError> {
        let Some(end) = bindings::skip_until_end(&self.tokens, self.index, stops) else {
            return Err(self.fail());
        };
        self.index = end;
        Ok(())
    }

    fn enter_nested(&mut self) -> Result<(), UnverifiedConfigError> {
        self.depth += 1;
        if self.depth > MAX_NESTING_DEPTH {
            return Err(self.fail());
        }
        Ok(())
    }

    fn classify_preset(&mut self, parts: &[String], allow_rules_suffix: bool) -> Result<(), UnverifiedConfigError> {
        let role = self.aliases.get(&parts[0]).copied();
        let tail: Vec<String> =
            if allow_rules_suffix && parts.len() > 1 && parts.last().is_some_and(|part| part == "rules") {
                parts[1..parts.len() - 1].to_vec()
            } else {
                parts[1..].to_vec()
            };
        let (preset, known) = classify_flat_preset(role, &tail);
        if !known {
            return Err(self.fail());
        }
        if let Some(preset) = preset {
            self.extends.push(preset.to_string());
        }
        Ok(())
    }

    fn parse_scalar(&mut self) -> Result<Value, UnverifiedConfigError> {
        let Some(token) = self.peek(0) else {
            return Err(self.fail());
        };
        let value = bindings::scalar_literal(token).ok_or_else(|| self.fail())?;
        self.index += 1;
        Ok(value)
    }

    fn parse_rule_value(&mut self) -> Result<Value, UnverifiedConfigError> {
        let bracket = Token::punct('[');
        if self.peek(0) != Some(&bracket) {
            return self.parse_scalar();
        }
        self.index += 1;
        let first = self.parse_scalar()?;
        self.skip_until(&[Token::punct(']')])?;
        self.consume(&Token::punct(']'))?;
        Ok(Value::Array(vec![first]))
    }

    fn parse_linter_options(&mut self, target: &mut Map<String, Value>) -> Result<(), UnverifiedConfigError> {
        self.enter_nested()?;
        self.consume(&Token::punct('{'))?;
        while self.peek(0).is_some() && !self.peek_is(0, &Token::punct('}')) {
            let key = self.read_key()?;
            if key == DIRECTIVE_OPTION {
                let value = self.parse_scalar()?;
                target.insert(key, value);
            } else {
                self.skip_until(&[Token::punct(','), Token::punct('}')])?;
            }
            if self.peek_is(0, &Token::punct(',')) {
                self.index += 1;
            }
        }
        self.consume(&Token::punct('}'))?;
        self.depth -= 1;
        Ok(())
    }

    fn parse_rules_object(&mut self) -> Result<Map<String, Value>, UnverifiedConfigError> {
        self.enter_nested()?;
        self.consume(&Token::punct('{'))?;
        let mut rules: Map<String, Value> = Map::new();
        while self.peek(0).is_some() && !self.peek_is(0, &Token::punct('}')) {
            if self.peek(0).is_some_and(|token| token.kind == TokenKind::Spread) {
                self.index += 1;
                let parts = self.read_member_chain()?;
                self.classify_preset(&parts, true)?;
            } else {
                let key = self.read_key()?;
                let value = self.parse_rule_value()?;
                rules.insert(key, value);
            }
            if self.peek_is(0, &Token::punct(',')) {
                self.index += 1;
            }
        }
        self.consume(&Token::punct('}'))?;
        self.depth -= 1;
        Ok(rules)
    }

    fn parse_object(&mut self) -> Result<(), UnverifiedConfigError> {
        self.enter_nested()?;
        self.consume(&Token::punct('{'))?;
        let mut has_files = false;
        let mut has_extends = false;
        let mut local_options: Map<String, Value> = Map::new();
        let mut local_rules: Map<String, Value> = Map::new();
        while self.peek(0).is_some() && !self.peek_is(0, &Token::punct('}')) {
            let key = self.read_key()?;
            has_extends = has_extends || key == "extends";
            match key.as_str() {
                "extends" => self.parse_item()?,
                "rules" => {
                    let rules = self.parse_rules_object()?;
                    local_rules.extend(rules);
                }
                "linterOptions" => self.parse_linter_options(&mut local_options)?,
                _ => {
                    let start = self.index;
                    self.skip_until(&[Token::punct(','), Token::punct('}')])?;
                    has_files = has_files
                        || (key == "files" && bindings::is_narrow_files_filter(&self.tokens, start, self.index));
                }
            }
            if self.peek_is(0, &Token::punct(',')) {
                self.index += 1;
            }
        }
        self.consume(&Token::punct('}'))?;
        self.depth -= 1;
        if !has_files || has_extends {
            self.rules.extend(local_rules);
            self.linter_options.extend(local_options);
        }
        Ok(())
    }

    fn parse_sequence(&mut self, open: char) -> Result<(), UnverifiedConfigError> {
        self.enter_nested()?;
        let Some(close) = bindings::close_by_open(open) else {
            return Err(self.fail());
        };
        self.consume(&Token::punct(open))?;
        while self.peek(0).is_some() && !self.peek_is(0, &Token::punct(close)) {
            self.parse_item()?;
            if self.peek_is(0, &Token::punct(',')) {
                self.index += 1;
            }
        }
        self.consume(&Token::punct(close))?;
        self.depth -= 1;
        Ok(())
    }

    fn parse_wrapper_call(&mut self, parts: &[String]) -> Result<(), UnverifiedConfigError> {
        let role = self.aliases.get(&parts[0]).copied();
        let tail = &parts[1..];
        let ignore_wrapper = role == Some("globalIgnores") && tail.is_empty();
        let config_wrapper = (role == Some("defineConfig") && tail.is_empty())
            || (role == Some("tseslint") && tail.len() == 1 && tail[0] == "config")
            || (role == Some("js") && tail.len() == 1 && tail[0] == "defineConfig");
        if ignore_wrapper {
            let Some(end) = bindings::skip_balanced_end(&self.tokens, self.index, '(') else {
                return Err(self.fail());
            };
            self.index = end;
            return Ok(());
        }
        if config_wrapper {
            return self.parse_sequence('(');
        }
        Err(self.fail())
    }

    fn parse_item(&mut self) -> Result<(), UnverifiedConfigError> {
        if self.peek(0).is_some_and(|token| token.kind == TokenKind::Spread) {
            self.index += 1;
            let parts = self.read_member_chain()?;
            if self.peek_is(0, &Token::punct('(')) {
                return Err(self.fail());
            }
            return self.classify_preset(&parts, false);
        }
        if self.peek_is(0, &Token::punct('[')) {
            return self.parse_sequence('[');
        }
        if self.peek_is(0, &Token::punct('{')) {
            return self.parse_object();
        }
        let parts = self.read_member_chain()?;
        if self.peek_is(0, &Token::punct('(')) {
            self.parse_wrapper_call(&parts)
        } else {
            self.classify_preset(&parts, false)
        }
    }

    fn parse_root(mut self) -> Result<Map<String, Value>, UnverifiedConfigError> {
        if self.peek_is(0, &Token::punct('[')) {
            self.parse_sequence('[')?;
        } else {
            let parts = self.read_member_chain()?;
            if self.peek_is(0, &Token::punct('(')) {
                self.parse_wrapper_call(&parts)?;
            } else {
                return Err(self.fail());
            }
        }
        if !bindings::has_valid_tail(&self.tokens, self.index, self.bound_end) {
            return Err(self.fail());
        }
        let mut document = Map::new();
        document.insert(
            "extends".to_string(),
            Value::Array(self.extends.into_iter().map(Value::String).collect()),
        );
        document.insert("rules".to_string(), Value::Object(self.rules));
        document.insert("linterOptions".to_string(), Value::Object(self.linter_options));
        Ok(document)
    }
}

/// Parse an ESLint flat configuration into effective presets and rules.
pub fn parse_flat_config(project: &Project, path: &str) -> Result<Map<String, Value>, UnverifiedConfigError> {
    let Some(text) = project.reader.text(path) else {
        return Err(UnverifiedConfigError::new(path, format!("{path} is unreadable")));
    };
    let tokens = tokenize(&text);
    let Some((export_start, export_value)) = bindings::find_export_statement(&tokens) else {
        return Err(UnverifiedConfigError::new(
            path,
            format!("{path} {DYNAMIC_FLAT_CONFIG}"),
        ));
    };
    let (start, bound_end) = bindings::resolve_local_binding(&tokens, export_start, export_value);
    let aliases = extract_aliases(&tokens, export_value);
    FlatParser {
        path: path.to_string(),
        tokens,
        aliases,
        index: start,
        bound_end,
        depth: 0,
        extends: Vec::new(),
        rules: Map::new(),
        linter_options: Map::new(),
    }
    .parse_root()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::tests_support::TempProject;

    fn parse(source: &str) -> Result<Map<String, Value>, UnverifiedConfigError> {
        let project = TempProject::new();
        project.write("eslint.config.js", source);
        let loaded = crate::project::repository::loading::load_project(&project.path());
        parse_flat_config(&loaded, "eslint.config.js")
    }

    #[test]
    fn static_vite_config_collects_presets_and_rules() {
        let document = parse(
            "import js from '@eslint/js';\nimport reactHooks from 'eslint-plugin-react-hooks';\nimport jsxA11y from 'eslint-plugin-jsx-a11y';\nimport tseslint from 'typescript-eslint';\nexport default tseslint.config(\n { ignores: ['dist'] },\n { extends: [js.configs.recommended, ...tseslint.configs.strictTypeChecked, reactHooks.configs['recommended-latest'], jsxA11y.flatConfigs.recommended], files: ['**/*.{ts,tsx}'], rules: { '@typescript-eslint/switch-exhaustiveness-check': 'error' } },\n);\n",
        )
        .expect("static config");
        let extends: Vec<&str> = document["extends"]
            .as_array()
            .expect("extends")
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert!(extends.contains(&"@typescript-eslint/strict-type-checked"));
        assert!(extends.contains(&"plugin:react-hooks/recommended"));
        assert!(extends.contains(&"plugin:jsx-a11y/recommended"));
        assert_eq!(
            document["rules"]["@typescript-eslint/switch-exhaustiveness-check"],
            "error"
        );
    }

    #[test]
    fn dynamic_configs_are_unverifiable() {
        assert!(
            parse("import { buildConfig } from './helper.js';\nexport default buildConfig({ strict: true });\n")
                .is_err()
        );
        assert!(parse("export default [{ rules: { a: dynamicSeverity } }];").is_err());
    }

    #[test]
    fn nested_objects_are_bounded() {
        let source = format!("export default {};\n", "[".repeat(80) + &"]".repeat(80));
        assert!(parse(&source).is_err());
    }
}
