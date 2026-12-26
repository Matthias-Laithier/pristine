use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use crate::syntax::fields::{child_by_field_id, field_ids};
use crate::syntax::{FUNCTION_KINDS, ParsedFile};

use super::names::{bound_names, declaration_names, function_var_names};
use super::{LEXICAL_SCOPES, LOCAL_BOUNDARIES, VAR_SCOPES};

#[derive(Default)]
pub struct ScriptScopes {
    names: FxHashMap<(usize, bool), FxHashSet<String>>,
}

impl ScriptScopes {
    pub fn new() -> Self {
        Self::default()
    }

    fn ensure_declared(&mut self, parsed: &ParsedFile, scope: Node<'_>, include_imports: bool) -> &FxHashSet<String> {
        self.names
            .entry((scope.id(), include_imports))
            .or_insert_with(|| scope_names(parsed, scope, include_imports))
    }

    pub fn declared(&mut self, parsed: &ParsedFile, scope: Node<'_>, include_imports: bool) -> FxHashSet<String> {
        self.ensure_declared(parsed, scope, include_imports).clone()
    }

    pub fn is_shadowed(&mut self, parsed: &ParsedFile, node: Node<'_>, name: &str, include_imports: bool) -> bool {
        let mut current = node.parent();
        while let Some(scope) = current {
            let kind = parsed.kind_of(scope);
            if (FUNCTION_KINDS.contains(&kind) || LEXICAL_SCOPES.contains(&kind))
                && self.ensure_declared(parsed, scope, include_imports).contains(name)
            {
                return true;
            }
            current = scope.parent();
        }
        false
    }
}

fn parameter_node<'t>(parsed: &ParsedFile, scope: Node<'t>, kind: &str) -> Option<Node<'t>> {
    let fields = field_ids(parsed.language);
    if FUNCTION_KINDS.contains(&kind) {
        return child_by_field_id(scope, fields.parameters).or_else(|| child_by_field_id(scope, fields.parameter));
    }
    let field = match kind {
        "catch_clause" => fields.parameter,
        "for_in_statement" => fields.left,
        _ => return None,
    };
    child_by_field_id(scope, field)
}

pub fn scope_names(parsed: &ParsedFile, scope: Node<'_>, include_imports: bool) -> FxHashSet<String> {
    let kind = parsed.kind_of(scope);
    let mut names = bound_names(parsed, parameter_node(parsed, scope, kind));
    collect_scope_names(parsed, scope, include_imports, VAR_SCOPES.contains(&kind), &mut names);
    names
}

fn collect_scope_names(
    parsed: &ParsedFile,
    scope: Node<'_>,
    include_imports: bool,
    hoist_vars: bool,
    names: &mut FxHashSet<String>,
) {
    let mut pending: Vec<(Node<'_>, bool)> = Vec::new();
    push_child_entries(scope, false, &mut pending);
    while let Some((node, in_block)) = pending.pop() {
        if !in_block {
            names.extend(declaration_names(parsed, node, include_imports));
        }
        if hoist_vars {
            names.extend(function_var_names(parsed, node));
        }
        let kind = parsed.kind_of(node);
        let enters_block = in_block || LEXICAL_SCOPES.contains(&kind);
        if !LOCAL_BOUNDARIES.contains(&kind) && (!enters_block || hoist_vars) && node.named_child_count() > 0 {
            push_child_entries(node, enters_block, &mut pending);
        }
    }
}

fn push_child_entries<'t>(node: Node<'t>, enters_block: bool, out: &mut Vec<(Node<'t>, bool)>) {
    let mut cursor = node.walk();
    if !cursor.goto_first_child() {
        return;
    }
    loop {
        let child = cursor.node();
        if child.is_named() {
            out.push((child, enters_block));
        }
        if !cursor.goto_next_sibling() {
            break;
        }
    }
}
