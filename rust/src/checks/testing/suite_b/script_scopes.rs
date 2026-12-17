use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use crate::clients::literals::string_content;
use crate::clients::script_calls::{bound_names, function_var_names, local_nodes};
use crate::clients::script_imports::{binding_targets, import_bindings};
use crate::syntax::python_scopes::{ancestors, own_nodes};
use crate::syntax::{FUNCTION_KINDS, ParsedFile, named_children};

pub(super) const FRAMEWORKS: &[&str] = &["vitest", "@jest/globals"];
pub(super) const TEST_NAMES: &[&str] = &["test", "it"];
pub(super) const MODIFIERS: &[&str] = &["only", "skip", "todo", "concurrent", "sequential", "each", "for"];
pub(super) const SCRIPT_TEST_SUFFIXES: &[&str] = &[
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

const LEXICAL_SCOPES: &[&str] = &["statement_block", "catch_clause", "for_statement", "for_in_statement"];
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

pub(super) fn imported_names(parsed: &ParsedFile, statement: Node<'_>) -> FxHashMap<String, String> {
    let module = string_content(parsed, statement.child_by_field_name("source")).unwrap_or_default();
    let mut members = FxHashMap::default();
    for binding in import_bindings(statement) {
        for (local, target) in binding_targets(parsed, binding, &module, false) {
            let value = if binding.kind() == "named_imports" {
                let prefix = format!("{module}/");
                let name = target.strip_prefix(&prefix).unwrap_or(&target);
                format!("{module}.{name}")
            } else {
                module.clone()
            };
            members.entry(local).or_insert(value);
        }
    }
    members
}

fn bound_by(parsed: &ParsedFile, node: Node<'_>) -> FxHashSet<String> {
    if matches!(node.kind(), "assignment_expression" | "augmented_assignment_expression") {
        let target = node.child_by_field_name("left");
        return target
            .filter(|target| target.kind() == "identifier")
            .map(|target| [parsed.node_text(target).to_string()].into_iter().collect())
            .unwrap_or_default();
    }
    if node.kind() == "for_in_statement" {
        return if node
            .child_by_field_name("kind")
            .is_some_and(|kind| matches!(parsed.node_text(kind), "let" | "const"))
        {
            bound_names(parsed, node.child_by_field_name("left"))
        } else {
            FxHashSet::default()
        };
    }
    let field = match node.kind() {
        "variable_declarator" | "function_declaration" | "class_declaration" => "name",
        "required_parameter" | "optional_parameter" => "pattern",
        "arrow_function" | "catch_clause" => "parameter",
        _ => "",
    };
    bound_names(parsed, node.child_by_field_name(field))
}

fn scope_bindings(parsed: &ParsedFile, scope: Node<'_>) -> FxHashMap<String, Option<String>> {
    let mut imports = FxHashMap::default();
    let mut local = bound_by(parsed, scope);
    for node in own_nodes(scope, SCOPES, None) {
        if node.kind() == "import_statement" {
            for (name, target) in imported_names(parsed, node) {
                imports.entry(name).or_insert(target);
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
    let mut bindings: FxHashMap<String, Option<String>> =
        imports.into_iter().map(|(name, target)| (name, Some(target))).collect();
    for name in local {
        bindings.insert(name, None);
    }
    bindings
}

#[derive(Default)]
pub(super) struct ScriptResolution {
    scopes: FxHashMap<usize, FxHashMap<String, Option<String>>>,
    calls: FxHashMap<usize, String>,
}

impl ScriptResolution {
    pub(super) fn new() -> Self {
        Self::default()
    }

    fn binding(&mut self, parsed: &ParsedFile, scope: Node<'_>, name: &str) -> (bool, Option<String>) {
        let scope_id = scope.id();
        if !self.scopes.contains_key(&scope_id) {
            self.scopes.insert(scope_id, scope_bindings(parsed, scope));
        }
        match self.scopes.get(&scope_id).and_then(|bindings| bindings.get(name)) {
            Some(value) => (true, value.clone()),
            None => (false, None),
        }
    }

    pub(super) fn qualified(&mut self, parsed: &ParsedFile, call: Node<'_>) -> String {
        if let Some(cached) = self.calls.get(&call.id()) {
            return cached.clone();
        }
        let callee = parsed.callee_of(call);
        let (head, separator, tail) = match callee.split_once('.') {
            Some((head, tail)) => (head, ".", tail),
            None => (callee.as_ref(), "", ""),
        };
        let value =
            resolve(parsed, head, call, self).map_or_else(String::new, |binding| format!("{binding}{separator}{tail}"));
        self.calls.insert(call.id(), value.clone());
        value
    }
}

fn resolve(parsed: &ParsedFile, name: &str, at: Node<'_>, resolution: &mut ScriptResolution) -> Option<String> {
    for scope in ancestors(at).into_iter().filter(|scope| SCOPES.contains(&scope.kind())) {
        let (found, value) = resolution.binding(parsed, scope, name);
        if found {
            return value;
        }
    }
    GLOBALS.contains(&name).then(|| name.to_string())
}

fn framework_target<'tree>(parsed: &ParsedFile, call: Node<'tree>) -> Node<'tree> {
    let Some(function) = call
        .child_by_field_name("function")
        .filter(|node| node.kind() == "call_expression")
    else {
        return call;
    };
    if function.child_by_field_name("function").is_none() {
        return call;
    }
    let callee = parsed.callee_of(function);
    if matches!(callee.rsplit('.').next(), Some("each" | "for")) {
        function
    } else {
        call
    }
}

pub(super) fn framework_call(
    parsed: &ParsedFile,
    call: Node<'_>,
    names: &[&str],
    resolution: &mut ScriptResolution,
) -> bool {
    let target = framework_target(parsed, call);
    let callee = parsed.callee_of(target);
    if let Some((_, tail)) = callee.split_once('.') {
        let mut members = tail.split('.');
        let first = members.next().unwrap_or("");
        if !names.contains(&first) && !MODIFIERS.contains(&first) {
            return false;
        }
        if !members.all(|member| MODIFIERS.contains(&member)) {
            return false;
        }
    }
    let qualified = resolution.qualified(parsed, target);
    let mut parts = qualified.split('.');
    let first = parts.next().unwrap_or("");
    let first = if FRAMEWORKS.contains(&first) {
        parts.next().unwrap_or("")
    } else {
        first
    };
    names.contains(&first) && parts.all(|part| MODIFIERS.contains(&part))
}

fn callback<'tree>(call: Node<'tree>) -> Option<Node<'tree>> {
    let arguments = call.child_by_field_name("arguments")?;
    named_children(arguments)
        .into_iter()
        .rev()
        .find(|node| FUNCTION_KINDS.contains(&node.kind()))
}

pub(super) struct ScriptTests<'tree> {
    pub(super) resolution: ScriptResolution,
    pub(super) callbacks: Vec<Node<'tree>>,
}

pub(super) fn resolved_tests<'tree>(parsed: &'tree ParsedFile) -> ScriptTests<'tree> {
    let mut resolution = ScriptResolution::new();
    let mut callbacks = Vec::new();
    if parsed.language.is_script()
        && parsed
            .pure_path()
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| SCRIPT_TEST_SUFFIXES.iter().any(|suffix| name.ends_with(suffix)))
    {
        for call in parsed.nodes_of(&["call_expression"]) {
            if let Some(body) = callback(call)
                && framework_call(parsed, call, TEST_NAMES, &mut resolution)
            {
                callbacks.push(body);
            }
        }
    }
    ScriptTests { resolution, callbacks }
}
