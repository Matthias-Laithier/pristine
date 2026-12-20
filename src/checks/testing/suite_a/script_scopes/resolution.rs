use rustc_hash::FxHashMap;
use tree_sitter::Node;

use super::FRAMEWORKS;
use crate::syntax::ParsedFile;

#[derive(Debug, Default)]
pub struct ScriptResolution {
    calls: FxHashMap<usize, String>,
}

impl ScriptResolution {
    pub fn resolve(&mut self, parsed: &ParsedFile, name: &str, at: Node<'_>) -> Option<String> {
        parsed.script_test_semantics().resolve(parsed, name, at)
    }

    pub fn qualified(&mut self, parsed: &ParsedFile, call: Node<'_>) -> String {
        if let Some(found) = self.calls.get(&call.id()) {
            return found.clone();
        }
        let qualified = parsed.script_test_semantics().qualified(parsed, call);
        self.calls.insert(call.id(), qualified.clone());
        qualified
    }

    pub(super) fn framework_head(&mut self, parsed: &ParsedFile, call: Node<'_>, names: &[&str]) -> bool {
        let qualified = self.qualified(parsed, call);
        let mut parts = qualified.split('.');
        let head = parts.next().unwrap_or("");
        let head = if FRAMEWORKS.contains(&head) {
            parts.next().unwrap_or("")
        } else {
            head
        };
        names.contains(&head) && parts.all(|part| super::MODIFIERS.contains(&part))
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::parse as parse_file;
    use super::super::{nodes_in_spans, owned_calls, script_tests};
    use crate::syntax::{Language, ParsedFile};

    fn parse(path: &str, source: &str) -> ParsedFile {
        parse_file(path, Language::TypeScript, source)
    }

    #[test]
    fn framework_calls_follow_imports_aliases_and_modifiers() {
        let parsed = parse(
            "tests/orders.test.ts",
            "import { test as check, it } from \"vitest\";\nimport * as framework from \"@jest/globals\";\nimport { test as other } from \"other\";\ncheck(\"a\", () => {});\nframework.it.only(\"b\", function () {});\nit.each([1])(\"c\", () => {});\nother(\"d\", () => {});\n",
        );
        let tests = script_tests(&parsed);
        assert_eq!(tests.callbacks.len(), 3);
    }

    #[test]
    fn scopes_shadow_globals_lexically_and_function_wide() {
        let parsed = parse(
            "tests/orders.test.ts",
            "test(\"local\", () => {\ntry { fail(); } catch (Math) { Math.random(); }\nMath.random();\nfor (var setTimeout of fakes) {}\nsetTimeout(done, 5);\n});\n",
        );
        let mut tests = script_tests(&parsed);
        let body = tests.callbacks[0];
        let qualified: Vec<String> = owned_calls(body)
            .iter()
            .map(|call| tests.resolution.qualified(&parsed, *call))
            .collect();
        assert_eq!(qualified, ["", "", "Math.random", ""]);
    }

    #[test]
    fn unicode_aliases_resolve_and_destructuring_defaults_stay_visible() {
        let parsed = parse(
            "tests/orders.test.ts",
            "import { test as vérifier, vi as horloge } from \"vitest\";\nvérifier(\"é\", () => {\nhorloge.useFakeTimers();\nconst { value = Math.random() } = options;\nMath.random();\n});\n",
        );
        let mut tests = script_tests(&parsed);
        assert_eq!(tests.callbacks.len(), 1);
        let body = tests.callbacks[0];
        let qualified: Vec<String> = owned_calls(body)
            .iter()
            .map(|call| tests.resolution.qualified(&parsed, *call))
            .collect();
        assert_eq!(qualified, ["vitest.vi.useFakeTimers", "Math.random", "Math.random"]);
    }

    #[test]
    fn nodes_in_spans_merges_overlapping_containers() {
        let parsed = parse("tests/orders.test.ts", "a();\ntest(\"x\", () => { b(); });\nc();\n");
        let calls = parsed.nodes_of(&["call_expression"]);
        let body = script_tests(&parsed).callbacks[0];
        let found = nodes_in_spans(&calls, &[body]);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].start_position().row, 1);
    }
}
