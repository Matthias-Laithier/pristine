mod imports;
mod scopes;

use std::sync::RwLock;

use rustc_hash::FxHashMap;
use tree_sitter::Node;

use super::ParsedFile;
use super::calls::callee_of;
use scopes::scope_bindings;

pub use imports::script_imported_names;

pub const SCRIPT_TEST_LEXICAL_SCOPES: &[&str] =
    &["statement_block", "catch_clause", "for_statement", "for_in_statement"];
pub const SCRIPT_TEST_GLOBALS: &[&str] = &[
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
pub const SCRIPT_TEST_SCOPES: &[&str] = &[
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

#[derive(Debug)]
pub struct ScriptTestSemantics {
    imports: FxHashMap<String, String>,
    scopes: RwLock<FxHashMap<usize, FxHashMap<String, Option<String>>>>,
}

impl ScriptTestSemantics {
    pub(crate) fn build(parsed: &ParsedFile) -> Self {
        let mut imports = FxHashMap::default();
        if parsed.text.contains("import") && parsed.has_kind("import_statement") {
            for statement in parsed.nodes_of(&["import_statement"]) {
                imports.extend(script_imported_names(parsed, statement));
            }
        }
        Self {
            imports,
            scopes: RwLock::new(FxHashMap::default()),
        }
    }

    #[inline]
    pub fn imports(&self) -> &FxHashMap<String, String> {
        &self.imports
    }

    #[inline]
    pub fn is_relevant(&self, name: &str) -> bool {
        SCRIPT_TEST_GLOBALS.contains(&name) || self.imports.contains_key(name)
    }

    #[cfg(test)]
    pub(crate) fn cached_scope_count(&self) -> usize {
        self.scopes.read().unwrap_or_else(|err| err.into_inner()).len()
    }

    fn scope_binding(&self, parsed: &ParsedFile, scope: Node<'_>, name: &str) -> Option<Option<String>> {
        if !SCRIPT_TEST_SCOPES.contains(&scope.kind()) {
            return None;
        }
        let id = scope.id();
        {
            let guard = self.scopes.read().unwrap_or_else(|err| err.into_inner());
            if let Some(bindings) = guard.get(&id) {
                return bindings.get(name).cloned();
            }
        }
        let computed = scope_bindings(parsed, scope, &self.imports);
        let found = computed.get(name).cloned();
        let mut guard = self.scopes.write().unwrap_or_else(|err| err.into_inner());
        guard.entry(id).or_insert(computed);
        found
    }

    pub fn resolve(&self, parsed: &ParsedFile, name: &str, at: Node<'_>) -> Option<String> {
        if !self.is_relevant(name) {
            return None;
        }
        let mut current = at.parent();
        while let Some(scope) = current {
            if let Some(value) = self.scope_binding(parsed, scope, name) {
                return value;
            }
            current = scope.parent();
        }
        SCRIPT_TEST_GLOBALS.contains(&name).then(|| name.to_string())
    }

    pub fn qualified(&self, parsed: &ParsedFile, call: Node<'_>) -> String {
        let callee = callee_of(&parsed.text, call);
        let (head, tail) = callee.split_once('.').unwrap_or((callee.as_ref(), ""));
        let Some(binding) = self.resolve(parsed, head, call) else {
            return String::new();
        };
        if tail.is_empty() {
            binding
        } else {
            format!("{binding}.{tail}")
        }
    }
}

impl ParsedFile {
    pub fn script_test_semantics(&self) -> &ScriptTestSemantics {
        self.script_test_semantics
            .get_or_init(|| ScriptTestSemantics::build(self))
    }
}
