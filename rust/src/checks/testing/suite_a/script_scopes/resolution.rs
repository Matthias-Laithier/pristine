use super::{FRAMEWORKS, GLOBALS, LEXICAL_SCOPES, SCOPES};
use crate::clients::literals::string_content;
use crate::clients::script_calls::{bound_names, function_var_names, local_nodes};
use crate::clients::script_imports::{binding_targets, import_bindings as script_import_bindings};
use crate::syntax::calls::callee_of;
use crate::syntax::python_scopes::{ancestors, own_nodes};
use crate::syntax::{FUNCTION_KINDS, ParsedFile};
use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;
fn assignment_targets(parsed: &ParsedFile, node: Node<'_>) -> FxHashSet<String> {
    node.child_by_field_name("left")
        .filter(|target| target.kind() == "identifier")
        .map(|target| [parsed.node_text(target).to_string()].into_iter().collect())
        .unwrap_or_default()
}
fn declared_kind_names(parsed: &ParsedFile, node: Node<'_>) -> FxHashSet<String> {
    match parsed.text_of(node.child_by_field_name("kind")) {
        Some("let" | "const") => bound_names(parsed, node.child_by_field_name("left")),
        _ => FxHashSet::default(),
    }
}
fn field_bound_names(parsed: &ParsedFile, node: Node<'_>) -> FxHashSet<String> {
    let field = match node.kind() {
        "variable_declarator" | "function_declaration" | "class_declaration" => "name",
        "required_parameter" | "optional_parameter" => "pattern",
        "arrow_function" | "catch_clause" => "parameter",
        _ => return bound_names(parsed, None),
    };
    bound_names(parsed, node.child_by_field_name(field))
}
fn bound_by(parsed: &ParsedFile, node: Node<'_>) -> FxHashSet<String> {
    match node.kind() {
        "assignment_expression" | "augmented_assignment_expression" => assignment_targets(parsed, node),
        "for_in_statement" => declared_kind_names(parsed, node),
        _ => field_bound_names(parsed, node),
    }
}
fn member_value(module: &str, binding: Node<'_>, target: &str) -> String {
    if binding.kind() != "named_imports" {
        return module.to_string();
    }
    let name = target.get(module.len() + 1..).unwrap_or("");
    format!("{module}.{name}")
}
fn imported_names(parsed: &ParsedFile, statement: Node<'_>) -> FxHashMap<String, String> {
    let module = string_content(parsed, statement.child_by_field_name("source")).unwrap_or_default();
    let mut members = FxHashMap::default();
    for binding in script_import_bindings(statement) {
        for (local, target) in binding_targets(parsed, binding, &module, false) {
            let value = member_value(&module, binding, &target);
            members.entry(local).or_insert(value);
        }
    }
    members
}
fn scope_bindings(parsed: &ParsedFile, scope: Node<'_>) -> FxHashMap<String, Option<String>> {
    let nodes = own_nodes(scope, SCOPES, None);
    let mut bindings: FxHashMap<String, Option<String>> = FxHashMap::default();
    for node in nodes.iter().filter(|node| node.kind() == "import_statement") {
        for (name, value) in imported_names(parsed, *node) {
            bindings.entry(name).or_insert(Some(value));
        }
    }
    let declarations = nodes
        .iter()
        .filter(|node| node.kind() != "import_statement" && !LEXICAL_SCOPES.contains(&node.kind()));
    let mut local: FxHashSet<String> = declarations.flat_map(|node| bound_by(parsed, *node)).collect();
    local.extend(bound_by(parsed, scope));
    if FUNCTION_KINDS.contains(&scope.kind()) || scope.kind() == "program" {
        local.extend(
            local_nodes(parsed, scope, true)
                .into_iter()
                .flat_map(|node| function_var_names(parsed, node)),
        );
    }
    for name in local {
        bindings.insert(name, None);
    }
    bindings
}
#[derive(Debug, Default)]
pub struct ScriptResolution {
    scopes: FxHashMap<usize, FxHashMap<String, Option<String>>>,
    calls: FxHashMap<usize, String>,
}
impl ScriptResolution {
    fn binding(&mut self, parsed: &ParsedFile, scope: Node<'_>, name: &str) -> Option<Option<String>> {
        let bindings = self
            .scopes
            .entry(scope.id())
            .or_insert_with(|| scope_bindings(parsed, scope));
        bindings.get(name).cloned()
    }
    pub fn resolve(&mut self, parsed: &ParsedFile, name: &str, at: Node<'_>) -> Option<String> {
        for scope in ancestors(at) {
            if SCOPES.contains(&scope.kind())
                && let Some(value) = self.binding(parsed, scope, name)
            {
                return value;
            }
        }
        GLOBALS.contains(&name).then(|| name.to_string())
    }
    pub fn qualified(&mut self, parsed: &ParsedFile, call: Node<'_>) -> String {
        if let Some(found) = self.calls.get(&call.id()) {
            return found.clone();
        }
        let callee = callee_of(&parsed.text, call);
        let (head, tail) = callee.split_once('.').unwrap_or((callee.as_ref(), ""));
        let qualified = self.resolve(parsed, head, call).map_or_else(String::new, |binding| {
            if tail.is_empty() {
                binding
            } else {
                format!("{binding}.{tail}")
            }
        });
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
