use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use crate::clients::syntax::{ancestors, named_children};
use crate::syntax::{FUNCTION_KINDS, ParsedFile};

use super::names::{bound_names, declaration_names, function_var_names};
use super::{LEXICAL_SCOPES, LOCAL_BOUNDARIES, SCOPE_PARAM_FIELDS, VAR_SCOPES};

#[derive(Default)]
pub struct ScriptScopes {
    names: FxHashMap<(usize, bool), FxHashSet<String>>,
}

impl ScriptScopes {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn declared(&mut self, parsed: &ParsedFile, scope: Node<'_>, include_imports: bool) -> FxHashSet<String> {
        let key = (scope.id(), include_imports);
        if let Some(cached) = self.names.get(&key) {
            return cached.clone();
        }
        let names = scope_names(parsed, scope, include_imports);
        self.names.insert(key, names.clone());
        names
    }

    pub fn is_shadowed(&mut self, parsed: &ParsedFile, node: Node<'_>, name: &str, include_imports: bool) -> bool {
        for scope in ancestors(node) {
            if (FUNCTION_KINDS.contains(&scope.kind()) || LEXICAL_SCOPES.contains(&scope.kind()))
                && self.declared(parsed, scope, include_imports).contains(name)
            {
                return true;
            }
        }
        false
    }
}

fn parameter_node(scope: Node<'_>) -> Option<Node<'_>> {
    if FUNCTION_KINDS.contains(&scope.kind()) {
        return scope
            .child_by_field_name("parameters")
            .or_else(|| scope.child_by_field_name("parameter"));
    }
    let field = SCOPE_PARAM_FIELDS
        .iter()
        .find(|(kind, _)| *kind == scope.kind())
        .map(|(_, field)| *field)
        .unwrap_or("");
    scope.child_by_field_name(field)
}

pub fn scope_names(parsed: &ParsedFile, scope: Node<'_>, include_imports: bool) -> FxHashSet<String> {
    let mut names = bound_names(parsed, parameter_node(scope));
    collect_scope_names(
        parsed,
        scope,
        include_imports,
        VAR_SCOPES.contains(&scope.kind()),
        &mut names,
    );
    names
}

fn collect_scope_names(
    parsed: &ParsedFile,
    scope: Node<'_>,
    include_imports: bool,
    hoist_vars: bool,
    names: &mut FxHashSet<String>,
) {
    let mut pending: Vec<(Node<'_>, bool)> = child_entries(scope, false);
    while let Some((node, in_block)) = pending.pop() {
        if !in_block {
            names.extend(declaration_names(parsed, node, include_imports));
        }
        if hoist_vars {
            names.extend(function_var_names(parsed, node));
        }
        let enters_block = in_block || LEXICAL_SCOPES.contains(&node.kind());
        if !LOCAL_BOUNDARIES.contains(&node.kind()) && (!enters_block || hoist_vars) && node.named_child_count() > 0 {
            pending.extend(child_entries(node, enters_block));
        }
    }
}

fn child_entries(node: Node<'_>, enters_block: bool) -> Vec<(Node<'_>, bool)> {
    named_children(node)
        .into_iter()
        .map(|child| (child, enters_block))
        .collect()
}
