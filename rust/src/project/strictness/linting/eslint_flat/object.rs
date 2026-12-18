use serde_json::{Map, Value};

use crate::project::strictness::linting::eslint_flat::bindings;
use crate::project::strictness::linting::eslint_flat::parser::{CheckResult, Document, FlatParser};
use crate::project::strictness::linting::eslint_flat::tokens::{Token, TokenKind};

const DIRECTIVE_OPTION: &str = "reportUnusedDisableDirectives";
#[derive(Default)]
struct ObjectState {
    has_files: bool,
    has_extends: bool,
    options: Document,
    rules: Document,
}
impl FlatParser {
    fn parse_scalar(&mut self) -> CheckResult<Value> {
        let token = self.peek(0).ok_or_else(|| self.fail())?;
        let value = bindings::scalar_literal(token).ok_or_else(|| self.fail())?;
        self.index += 1;
        Ok(value)
    }
    fn parse_rule_value(&mut self) -> CheckResult<Value> {
        if !self.peek_is(0, &Token::punct('[')) {
            return self.parse_scalar();
        }
        self.index += 1;
        let first = self.parse_scalar()?;
        self.skip_until(&[Token::punct(']')])?;
        self.consume(&Token::punct(']'))?;
        Ok(Value::Array(vec![first]))
    }
    fn parse_linter_options(&mut self, target: &mut Document) -> CheckResult<()> {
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
    fn parse_rule_entry(&mut self, rules: &mut Document) -> CheckResult<()> {
        if self.peek(0).is_some_and(|token| token.kind == TokenKind::Spread) {
            self.index += 1;
            let parts = self.read_member_chain()?;
            return self.classify_preset(&parts, true);
        }
        let key = self.read_key()?;
        let value = self.parse_rule_value()?;
        rules.insert(key, value);
        Ok(())
    }
    fn parse_rules_object(&mut self) -> CheckResult<Document> {
        self.enter_nested()?;
        self.consume(&Token::punct('{'))?;
        let mut rules: Document = Map::new();
        while self.peek(0).is_some() && !self.peek_is(0, &Token::punct('}')) {
            self.parse_rule_entry(&mut rules)?;
            if self.peek_is(0, &Token::punct(',')) {
                self.index += 1;
            }
        }
        self.consume(&Token::punct('}'))?;
        self.depth -= 1;
        Ok(rules)
    }
    fn parse_object_entry(&mut self, state: &mut ObjectState) -> CheckResult<()> {
        let key = self.read_key()?;
        state.has_extends = state.has_extends || key == "extends";
        match key.as_str() {
            "extends" => self.parse_item()?,
            "rules" => state.rules.extend(self.parse_rules_object()?),
            "linterOptions" => self.parse_linter_options(&mut state.options)?,
            _ => {
                let start = self.index;
                self.skip_until(&[Token::punct(','), Token::punct('}')])?;
                state.has_files = state.has_files
                    || (key == "files" && bindings::is_narrow_files_filter(&self.tokens, start, self.index));
            }
        }
        if self.peek_is(0, &Token::punct(',')) {
            self.index += 1;
        }
        Ok(())
    }
    pub(super) fn parse_root(mut self) -> CheckResult<Document> {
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
        Ok(self.document())
    }
    pub(super) fn parse_object(&mut self) -> CheckResult<()> {
        self.enter_nested()?;
        self.consume(&Token::punct('{'))?;
        let mut state = ObjectState::default();
        while self.peek(0).is_some() && !self.peek_is(0, &Token::punct('}')) {
            self.parse_object_entry(&mut state)?;
        }
        self.consume(&Token::punct('}'))?;
        self.depth -= 1;
        if !state.has_files || state.has_extends {
            self.rules.extend(state.rules);
            self.linter_options.extend(state.options);
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use serde_json::{Map, Value};

    use crate::project::strictness::linting::shared::UnverifiedConfigError as ConfigError;
    use crate::project::tests_support::TempProject;

    use super::super::parse_flat_config;

    fn parse(source: &str) -> Result<Map<String, Value>, ConfigError> {
        let project = TempProject::new();
        project.write("eslint.config.js", source);
        let loaded = crate::project::repository::loading::load_project(&project.path());
        parse_flat_config(&loaded, "eslint.config.js")
    }
    #[test]
    fn static_vite_config_collects_presets_and_rules() {
        let document = parse(
            "import js from '@eslint/js';\nimport reactHooks from 'eslint-plugin-react-hooks';\nimport jsxA11y from 'eslint-plugin-jsx-a11y';\n\
import tseslint from 'typescript-eslint';\nexport default tseslint.config(\n { ignores: ['dist'] },\n { extends: [js.configs.recommended, ...tseslint.configs.strictTypeChecked, reactHooks.configs['recommended-latest'], jsxA11y.flatConfigs.recommended], files: ['**/*.{ts,tsx}'], rules: { '@typescript-eslint/switch-exhaustiveness-check': 'error' } },\n);\n",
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
