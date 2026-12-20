use std::collections::BTreeMap;

use serde_json::{Map, Value};

use crate::project::repository::loading::Project;
use crate::project::strictness::linting::eslint_flat::bindings;
use crate::project::strictness::linting::eslint_flat::eslint_configurations::classify_flat_preset;
use crate::project::strictness::linting::eslint_flat::tokens::{Token, TokenKind, extract_aliases, tokenize};
use crate::project::strictness::linting::shared::UnverifiedConfigError as ConfigError;

#[path = "object.rs"]
mod object;
pub const DYNAMIC_FLAT_CONFIG: &str = "uses dynamic flat configuration that pristine cannot statically verify";
const MAX_NESTING_DEPTH: usize = 64;
type Document = Map<String, Value>;
type CheckResult<T> = Result<T, ConfigError>;
#[derive(Default)]
struct FlatParser {
    path: String,
    tokens: Vec<Token>,
    aliases: BTreeMap<String, &'static str>,
    index: usize,
    bound_end: Option<usize>,
    depth: usize,
    extends: Vec<String>,
    rules: Document,
    linter_options: Document,
}
impl FlatParser {
    fn fail(&self) -> ConfigError {
        ConfigError::new(&self.path, format!("{} {DYNAMIC_FLAT_CONFIG}", self.path))
    }
    fn peek(&self, offset: usize) -> Option<&Token> {
        self.tokens.get(self.index + offset)
    }
    fn peek_is(&self, offset: usize, expected: &Token) -> bool {
        self.peek(offset) == Some(expected)
    }
    fn consume(&mut self, expected: &Token) -> CheckResult<()> {
        if self.peek(0) != Some(expected) {
            return Err(self.fail());
        }
        self.index += 1;
        Ok(())
    }
    fn read_key(&mut self) -> CheckResult<String> {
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
    fn read_member_chain(&mut self) -> CheckResult<Vec<String>> {
        let Some((parts, index)) = bindings::read_member_chain(&self.tokens, self.index) else {
            return Err(self.fail());
        };
        self.index = index;
        Ok(parts)
    }
    fn skip_until(&mut self, stops: &[Token]) -> CheckResult<()> {
        let Some(end) = bindings::skip_until_end(&self.tokens, self.index, stops) else {
            return Err(self.fail());
        };
        self.index = end;
        Ok(())
    }
    fn enter_nested(&mut self) -> CheckResult<()> {
        self.depth += 1;
        if self.depth > MAX_NESTING_DEPTH {
            return Err(self.fail());
        }
        Ok(())
    }
    fn classify_preset(&mut self, parts: &[String], allow_rules_suffix: bool) -> CheckResult<()> {
        let role = self.aliases.get(&parts[0]).copied();
        let strip_rules = allow_rules_suffix && parts.len() > 1 && parts.last().is_some_and(|part| part == "rules");
        let tail = parts[1..parts.len() - usize::from(strip_rules)].to_vec();
        let (preset, known) = classify_flat_preset(role, &tail);
        if !known {
            return Err(self.fail());
        }
        self.extends.extend(preset.map(str::to_string));
        Ok(())
    }
    fn parse_sequence(&mut self, open: char) -> CheckResult<()> {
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
    fn parse_wrapper_call(&mut self, parts: &[String]) -> CheckResult<()> {
        let role = self.aliases.get(&parts[0]).copied();
        let tail = &parts[1..];
        let ignore_wrapper = role == Some("globalIgnores") && tail.is_empty();
        let config_wrapper = (role == Some("defineConfig") && tail.is_empty())
            || (role == Some("tseslint") && tail.len() == 1 && tail[0] == "config")
            || (role == Some("js") && tail.len() == 1 && tail[0] == "defineConfig");
        if ignore_wrapper {
            self.index = bindings::skip_balanced_end(&self.tokens, self.index, '(').ok_or_else(|| self.fail())?;
            return Ok(());
        }
        if config_wrapper {
            return self.parse_sequence('(');
        }
        Err(self.fail())
    }
    fn parse_item(&mut self) -> CheckResult<()> {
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
    fn document(self) -> Document {
        [
            (
                "extends".to_string(),
                Value::Array(self.extends.into_iter().map(Value::String).collect()),
            ),
            ("rules".to_string(), Value::Object(self.rules)),
            ("linterOptions".to_string(), Value::Object(self.linter_options)),
        ]
        .into_iter()
        .collect()
    }
}
pub fn parse_flat_config(project: &Project, path: &str) -> Result<Map<String, Value>, ConfigError> {
    let Some(text) = project.reader.text(path) else {
        return Err(ConfigError::new(path, format!("{path} is unreadable")));
    };
    let tokens = tokenize(&text);
    let Some((export_start, export_value)) = bindings::find_export_statement(&tokens) else {
        return Err(ConfigError::new(path, format!("{path} {DYNAMIC_FLAT_CONFIG}")));
    };
    let (start, bound_end) = bindings::resolve_local_binding(&tokens, export_start, export_value);
    let aliases = extract_aliases(&tokens, export_value);
    FlatParser {
        path: path.to_string(),
        tokens,
        aliases,
        index: start,
        bound_end,
        ..Default::default()
    }
    .parse_root()
}
