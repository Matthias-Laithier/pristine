mod branches;
mod clears;
mod context;
mod eval;
mod params;
mod record;
mod state;

use super::super::branches::PY_FN_KINDS;
use super::flow_forwarding::bindings_at;
use super::types::{
    Bindings, EnvEvents, EnvScopes, LocalBindings, OUTER_DECL_KINDS, OuterState, PyFileFlags, STOP_SCOPES,
};
use crate::checks::rules::safe_1_scattered_settings::shared::NodeCache;
use crate::syntax::fields::{child_by_field_id, field_ids};
use crate::syntax::{Language, ParsedFile};
pub(super) use branches::{py_if_branch_partition, py_try_handler_partition};
pub use context::PyBodyContext;
use params::seed_fn_params;
use record::record_body_assignments;
use rustc_hash::{FxHashMap, FxHashSet};
pub(crate) use state::{all_python_env_names, collect_scope_levels};
pub use state::{env_state_at, has_any_env_vars};
use tree_sitter::Node;

fn finish_scope<'tree>(mut ctx: PyBodyContext<'_, 'tree>, has_update: bool) -> (EnvEvents<'tree>, FxHashSet<String>) {
    record_body_assignments(&mut ctx, has_update);
    (ctx.events, ctx.declared)
}

fn module_scope<'a>(
    parsed: &'a ParsedFile,
    module_bindings: &Bindings,
    has_os: bool,
    has_update: bool,
) -> (EnvEvents<'a>, FxHashSet<String>) {
    finish_scope(
        PyBodyContext {
            parsed,
            body: parsed.root(),
            bindings: module_bindings,
            has_os,
            events: FxHashMap::default(),
            declared: FxHashSet::default(),
            outer: (FxHashMap::default(), FxHashSet::default()),
            nonlocal_names: FxHashSet::default(),
        },
        has_update,
    )
}

fn collect_child_identifiers(parsed: &ParsedFile, statement: Node<'_>, out: &mut FxHashSet<String>) {
    let mut cursor = statement.walk();
    if !cursor.goto_first_child() {
        return;
    }
    loop {
        let child = cursor.node();
        if child.is_named() && parsed.kind_of(child) == "identifier" {
            out.insert(parsed.node_text(child).to_string());
        }
        if !cursor.goto_next_sibling() {
            break;
        }
    }
}

fn push_named_children<'t>(node: Node<'t>, out: &mut Vec<Node<'t>>) {
    let mut cursor = node.walk();
    if !cursor.goto_first_child() {
        return;
    }
    loop {
        let child = cursor.node();
        if child.is_named() {
            out.push(child);
        }
        if !cursor.goto_next_sibling() {
            break;
        }
    }
}

fn body_nonlocals(parsed: &ParsedFile, body: Node<'_>, has_global_or_nonlocal: bool) -> FxHashSet<String> {
    let mut out = FxHashSet::default();
    if !has_global_or_nonlocal {
        return out;
    }
    let mut pending = vec![body];
    while let Some(node) = pending.pop() {
        let kind = parsed.kind_of(node);
        if OUTER_DECL_KINDS.contains(&kind) {
            collect_child_identifiers(parsed, node, &mut out);
        }
        if node.id() == body.id() || !STOP_SCOPES.contains(&kind) {
            push_named_children(node, &mut pending);
        }
    }
    out
}

fn body_scope<'tree>(
    parsed: &ParsedFile,
    body: Node<'tree>,
    (module_bindings, local_bindings): (&Bindings, &LocalBindings),
    has_os: bool,
    flags: PyFileFlags,
    state: (EnvEvents<'tree>, FxHashSet<String>),
    outer: OuterState,
) -> (EnvEvents<'tree>, FxHashSet<String>) {
    let (events, declared) = state;
    let fn_bindings = bindings_at(body, module_bindings, local_bindings);
    let nonlocal_names = body_nonlocals(parsed, body, flags.has_global_or_nonlocal);
    finish_scope(
        PyBodyContext {
            parsed,
            body,
            bindings: &fn_bindings,
            has_os,
            events,
            declared,
            outer,
            nonlocal_names,
        },
        flags.has_update,
    )
}

fn insert_function_scope<'tree>(
    scopes: &mut EnvScopes<'tree>,
    parsed: &ParsedFile,
    function: Node<'tree>,
    module_bindings: &Bindings,
    local_bindings: &LocalBindings,
    has_os: bool,
    flags: PyFileFlags,
) {
    let outer = collect_scope_levels(parsed, function, scopes, flags.has_pytest);
    let outer_bindings = bindings_at(function, module_bindings, local_bindings);
    let state = seed_fn_params(parsed, function, &outer_bindings, &outer, has_os);
    let body = child_by_field_id(function, field_ids(Language::Python).body);
    let scope = match body {
        Some(body) if parsed.kind_of(function) != "lambda" => body_scope(
            parsed,
            body,
            (module_bindings, local_bindings),
            has_os,
            flags,
            state,
            outer,
        ),
        _ => state,
    };
    scopes.insert(function.id(), scope);
}

pub fn build_python_scopes<'a>(
    parsed: &'a ParsedFile,
    module_bindings: &Bindings,
    local_bindings: &LocalBindings,
    has_os: bool,
    flags: PyFileFlags,
    nodes: &NodeCache<'a>,
) -> EnvScopes<'a> {
    let mut scopes: EnvScopes<'a> = FxHashMap::default();
    let (events, declared) = module_scope(parsed, module_bindings, has_os, flags.has_update);
    scopes.insert(parsed.root().id(), (events, declared));
    let mut functions: Vec<Node<'a>> = nodes.nodes(PY_FN_KINDS).collect();
    functions.sort_by_key(|function| function.start_byte());
    for function in functions.into_iter().filter(|function| {
        !flags.has_pytest
            || parsed.kind_of(*function) != "function_definition"
            || !parsed.function_name(*function).starts_with("pytest_")
    }) {
        insert_function_scope(
            &mut scopes,
            parsed,
            function,
            module_bindings,
            local_bindings,
            has_os,
            flags,
        );
    }
    scopes
}
