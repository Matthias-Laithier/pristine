//! Script test scopes and name resolution shared by the suite A test checks.
//!
//! Faithful port of the Python `pristine/checks/testing/script_scopes.py`
//! helpers: lexical bindings are collected per scope, cheaply cached by node
//! id, and qualified call names are resolved against those bindings.

use std::path::Path;

use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use crate::clients::literals::string_content;
use crate::clients::script_calls::{bound_names, function_var_names, local_nodes};
use crate::clients::script_imports::{binding_targets, import_bindings as script_import_bindings};
use crate::syntax::calls::callee_of;
use crate::syntax::python_scopes::{ancestors, own_nodes};
use crate::syntax::{FUNCTION_KINDS, ParsedFile};

pub const LEXICAL_SCOPES: &[&str] = &["statement_block", "catch_clause", "for_statement", "for_in_statement"];
pub const SCRIPT_TEST_SUFFIXES: &[&str] = &[
    ".test.ts",
    ".test.tsx",
    ".test.js",
    ".test.jsx",
    ".test.mts",
    ".test.cts",
    ".test.mjs",
    ".test.cjs",
    ".spec.ts",
    ".spec.tsx",
    ".spec.js",
    ".spec.jsx",
    ".spec.mts",
    ".spec.cts",
    ".spec.mjs",
    ".spec.cjs",
];
pub const TEST_NAMES: &[&str] = &["test", "it"];

const FRAMEWORKS: &[&str] = &["vitest", "@jest/globals"];
const GLOBALS: &[&str] = &[
    "test",
    "it",
    "expect",
    "vi",
    "jest",
    "describe",
    "beforeEach",
    "beforeAll",
    "Math",
    "setTimeout",
    "Date",
    "fit",
    "fdescribe",
    "xit",
    "xtest",
    "xdescribe",
];
const MODIFIERS: &[&str] = &["only", "skip", "todo", "concurrent", "sequential", "each", "for"];
const SCOPES: &[&str] = &[
    "function_definition",
    "function_declaration",
    "generator_function_declaration",
    "method_definition",
    "lambda",
    "arrow_function",
    "function_expression",
    "statement_block",
    "catch_clause",
    "for_statement",
    "for_in_statement",
    "program",
];
const BOUND_FIELDS: &[(&str, &str)] = &[
    ("variable_declarator", "name"),
    ("function_declaration", "name"),
    ("class_declaration", "name"),
    ("required_parameter", "pattern"),
    ("optional_parameter", "pattern"),
    ("arrow_function", "parameter"),
    ("catch_clause", "parameter"),
];

/// Whether `path` ends with a Vitest/Jest test or spec script suffix.
pub fn has_script_test_suffix(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| SCRIPT_TEST_SUFFIXES.iter().any(|suffix| name.ends_with(suffix)))
}

fn is_scope(kind: &str) -> bool {
    SCOPES.contains(&kind)
}

fn bound_by(parsed: &ParsedFile, node: Node<'_>) -> FxHashSet<String> {
    match node.kind() {
        "assignment_expression" | "augmented_assignment_expression" => node
            .child_by_field_name("left")
            .filter(|target| target.kind() == "identifier")
            .map(|target| [parsed.node_text(target).to_string()].into_iter().collect())
            .unwrap_or_default(),
        "for_in_statement" => {
            let kind = node
                .child_by_field_name("kind")
                .map(|kind| parsed.node_text(kind))
                .unwrap_or("");
            if matches!(kind, "let" | "const") {
                bound_names(parsed, node.child_by_field_name("left"))
            } else {
                FxHashSet::default()
            }
        }
        _ => {
            let field = BOUND_FIELDS
                .iter()
                .find(|(kind, _)| *kind == node.kind())
                .map(|(_, field)| *field)
                .unwrap_or("");
            bound_names(
                parsed,
                (!field.is_empty()).then(|| node.child_by_field_name(field)).flatten(),
            )
        }
    }
}

fn imported_names(parsed: &ParsedFile, statement: Node<'_>) -> FxHashMap<String, String> {
    let module = string_content(parsed, statement.child_by_field_name("source")).unwrap_or_default();
    let mut members = FxHashMap::default();
    for binding in script_import_bindings(statement) {
        for (local, target) in binding_targets(parsed, binding, &module, false) {
            let value = if binding.kind() == "named_imports" {
                let name = target.get(module.len() + 1..).unwrap_or("");
                format!("{module}.{name}")
            } else {
                module.clone()
            };
            members.entry(local).or_insert(value);
        }
    }
    members
}

fn scope_bindings(parsed: &ParsedFile, scope: Node<'_>) -> FxHashMap<String, Option<String>> {
    let mut imports: FxHashMap<String, Option<String>> = FxHashMap::default();
    let mut local = bound_by(parsed, scope);
    for node in own_nodes(scope, SCOPES, None) {
        if node.kind() == "import_statement" {
            for (name, value) in imported_names(parsed, node) {
                imports.entry(name).or_insert(Some(value));
            }
        } else if !LEXICAL_SCOPES.contains(&node.kind()) {
            local.extend(bound_by(parsed, node));
        }
    }
    if FUNCTION_KINDS.contains(&scope.kind()) || scope.kind() == "program" {
        for node in local_nodes(parsed, scope, true) {
            local.extend(function_var_names(parsed, node));
        }
    }
    for name in local {
        imports.insert(name, None);
    }
    imports
}

#[derive(Debug, Default)]
pub struct ScriptResolution {
    scopes: FxHashMap<usize, FxHashMap<String, Option<String>>>,
    calls: FxHashMap<usize, String>,
}

impl ScriptResolution {
    pub fn new() -> Self {
        Self::default()
    }

    fn binding(&mut self, parsed: &ParsedFile, scope: Node<'_>, name: &str) -> Option<Option<String>> {
        let bindings = self
            .scopes
            .entry(scope.id())
            .or_insert_with(|| scope_bindings(parsed, scope));
        bindings.get(name).cloned()
    }

    pub fn resolve(&mut self, parsed: &ParsedFile, name: &str, at: Node<'_>) -> Option<String> {
        for scope in ancestors(at) {
            if !is_scope(scope.kind()) {
                continue;
            }
            if let Some(value) = self.binding(parsed, scope, name) {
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
}

fn call_target_for_framework<'a>(parsed: &ParsedFile, call: Node<'a>) -> Node<'a> {
    let Some(function) = call.child_by_field_name("function") else {
        return call;
    };
    if function.kind() != "call_expression" {
        return call;
    }
    let inner = function.child_by_field_name("function");
    let callee = callee_of(&parsed.text, function);
    if inner.is_some() && matches!(callee.rsplit('.').next(), Some("each" | "for")) {
        return function;
    }
    call
}

pub fn framework_call(parsed: &ParsedFile, resolution: &mut ScriptResolution, call: Node<'_>, names: &[&str]) -> bool {
    let target = call_target_for_framework(parsed, call);
    let callee = callee_of(&parsed.text, target);
    if let Some((_, tail)) = callee.split_once('.') {
        let mut members = tail.split('.');
        let head = members.next().unwrap_or("");
        if !names.contains(&head) && !MODIFIERS.contains(&head) {
            return false;
        }
        if !members.all(|member| MODIFIERS.contains(&member)) {
            return false;
        }
    }
    let qualified = resolution.qualified(parsed, target);
    let mut parts = qualified.split('.');
    let mut head = parts.next().unwrap_or("");
    if FRAMEWORKS.contains(&head) {
        head = parts.next().unwrap_or("");
    }
    names.contains(&head) && parts.all(|part| MODIFIERS.contains(&part))
}

pub fn callback(call: Node<'_>) -> Option<Node<'_>> {
    let arguments = call.child_by_field_name("arguments")?;
    let mut cursor = arguments.walk();
    arguments
        .named_children(&mut cursor)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .find(|child| FUNCTION_KINDS.contains(&child.kind()))
}

pub struct ScriptTests<'a> {
    pub resolution: ScriptResolution,
    pub callbacks: Vec<Node<'a>>,
}

pub fn script_tests<'a>(parsed: &'a ParsedFile) -> ScriptTests<'a> {
    let mut resolution = ScriptResolution::new();
    let mut callbacks = Vec::new();
    if parsed.language.is_script() && has_script_test_suffix(parsed.pure_path()) {
        for call in parsed.nodes_of(&["call_expression"]) {
            let Some(body) = callback(call) else {
                continue;
            };
            if framework_call(parsed, &mut resolution, call, TEST_NAMES) {
                callbacks.push(body);
            }
        }
    }
    ScriptTests { resolution, callbacks }
}

/// Calls directly owned by `scope`, stopping at nested function boundaries.
pub fn owned_calls<'a>(scope: Node<'a>) -> Vec<Node<'a>> {
    own_nodes(scope, FUNCTION_KINDS, Some(&["call_expression"]))
}

/// Nodes whose full span sits inside one of the merged container spans.
pub fn nodes_in_spans<'a>(nodes: &[Node<'a>], containers: &[Node<'a>]) -> Vec<Node<'a>> {
    if nodes.is_empty() || containers.is_empty() {
        return Vec::new();
    }
    let mut spans: Vec<(usize, usize)> = containers
        .iter()
        .map(|node| (node.start_byte(), node.end_byte()))
        .collect();
    spans.sort_unstable();
    let mut starts: Vec<usize> = Vec::with_capacity(spans.len());
    let mut ends: Vec<usize> = Vec::with_capacity(spans.len());
    for (start, end) in spans {
        if let Some(last) = ends.last_mut()
            && start <= *last
        {
            *last = (*last).max(end);
            continue;
        }
        starts.push(start);
        ends.push(end);
    }
    nodes
        .iter()
        .copied()
        .filter(|node| {
            let index = starts.partition_point(|start| *start <= node.start_byte());
            index > 0 && node.end_byte() <= ends[index - 1]
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::syntax::Language;

    fn parse(path: &str, source: &str) -> ParsedFile {
        ParsedFile::parse(
            path.to_string(),
            Language::TypeScript,
            source.to_string(),
            crate::files::path_roles::is_test_path(Path::new(path)),
        )
        .expect("parse fixture")
    }

    #[test]
    fn framework_calls_follow_imports_aliases_and_modifiers() {
        let parsed = parse(
            "tests/orders.test.ts",
            "import { test as check, it } from \"vitest\";\n\
             import * as framework from \"@jest/globals\";\n\
             import { test as other } from \"other\";\n\
             check(\"a\", () => {});\n\
             framework.it.only(\"b\", function () {});\n\
             it.each([1])(\"c\", () => {});\n\
             other(\"d\", () => {});\n",
        );
        let tests = script_tests(&parsed);
        assert_eq!(tests.callbacks.len(), 3);
    }

    #[test]
    fn scopes_shadow_globals_lexically_and_function_wide() {
        let parsed = parse(
            "tests/orders.test.ts",
            "test(\"local\", () => {\n\
             try { fail(); } catch (Math) { Math.random(); }\n\
             Math.random();\n\
             for (var setTimeout of fakes) {}\n\
             setTimeout(done, 5);\n\
             });\n",
        );
        let mut tests = script_tests(&parsed);
        let body = tests.callbacks[0];
        let calls = owned_calls(body);
        let qualified: Vec<String> = calls
            .iter()
            .map(|call| tests.resolution.qualified(&parsed, *call))
            .collect();
        assert_eq!(qualified, ["", "", "Math.random", ""]);
    }

    #[test]
    fn unicode_aliases_resolve_and_destructuring_defaults_stay_visible() {
        let parsed = parse(
            "tests/orders.test.ts",
            "import { test as vérifier, vi as horloge } from \"vitest\";\n\
             vérifier(\"é\", () => {\n\
             horloge.useFakeTimers();\n\
             const { value = Math.random() } = options;\n\
             Math.random();\n\
             });\n",
        );
        let mut tests = script_tests(&parsed);
        assert_eq!(tests.callbacks.len(), 1);
        let body = tests.callbacks[0];
        let calls = owned_calls(body);
        let qualified: Vec<String> = calls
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
