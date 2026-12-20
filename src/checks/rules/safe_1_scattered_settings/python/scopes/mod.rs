mod branches;
mod clears;
mod context;
mod eval;
mod params;
mod record;
mod state;

use super::super::branches::PY_FN_KINDS;
use super::flow_forwarding::bindings_at;
use super::types::{Bindings, EnvEvents, EnvScopes, LocalBindings, OUTER_DECL_KINDS, OuterState, STOP_SCOPES};
use crate::checks::rules::safe_1_scattered_settings::shared::NodeCache;
use crate::syntax::parsing::owned_nodes;
use crate::syntax::{ParsedFile, named_children};
pub(super) use branches::{py_if_branch_partition, py_try_handler_partition};
pub use context::PyBodyContext;
use params::seed_fn_params;
use record::record_body_assignments;
use rustc_hash::{FxHashMap, FxHashSet};
pub(crate) use state::{all_python_env_names, collect_scope_levels};
pub use state::{env_state_at, has_any_env_vars};
use tree_sitter::Node;

fn finish_scope<'tree>(mut ctx: PyBodyContext<'_, 'tree>) -> (EnvEvents<'tree>, FxHashSet<String>) {
    record_body_assignments(&mut ctx);
    (ctx.events, ctx.declared)
}

fn module_scope<'a>(
    parsed: &'a ParsedFile,
    module_bindings: &Bindings,
    has_os: bool,
) -> (EnvEvents<'a>, FxHashSet<String>) {
    finish_scope(PyBodyContext {
        parsed,
        body: parsed.root(),
        bindings: module_bindings,
        has_os,
        events: FxHashMap::default(),
        declared: FxHashSet::default(),
        outer: (FxHashMap::default(), FxHashSet::default()),
        nonlocal_names: FxHashSet::default(),
    })
}

fn body_nonlocals(parsed: &ParsedFile, body: Node<'_>) -> FxHashSet<String> {
    if !parsed.text.contains("global") && !parsed.text.contains("nonlocal") {
        return FxHashSet::default();
    }
    owned_nodes(body, STOP_SCOPES)
        .into_iter()
        .filter(|statement| OUTER_DECL_KINDS.contains(&statement.kind()))
        .flat_map(named_children)
        .filter(|child| child.kind() == "identifier")
        .map(|child| parsed.node_text(child).to_string())
        .collect()
}

fn body_scope<'tree>(
    parsed: &ParsedFile,
    body: Node<'tree>,
    module_bindings: &Bindings,
    local_bindings: &LocalBindings,
    has_os: bool,
    state: (EnvEvents<'tree>, FxHashSet<String>),
    outer: OuterState,
) -> (EnvEvents<'tree>, FxHashSet<String>) {
    let (events, declared) = state;
    let fn_bindings = bindings_at(body, module_bindings, local_bindings);
    let nonlocal_names = body_nonlocals(parsed, body);
    finish_scope(PyBodyContext {
        parsed,
        body,
        bindings: &fn_bindings,
        has_os,
        events,
        declared,
        outer,
        nonlocal_names,
    })
}

fn insert_function_scope<'tree>(
    scopes: &mut EnvScopes<'tree>,
    parsed: &ParsedFile,
    function: Node<'tree>,
    module_bindings: &Bindings,
    local_bindings: &LocalBindings,
    has_os: bool,
) {
    let outer = collect_scope_levels(parsed, function, scopes);
    let outer_bindings = bindings_at(function, module_bindings, local_bindings);
    let (events, declared) = seed_fn_params(parsed, function, &outer_bindings, &outer, has_os);
    let body = function.child_by_field_name("body");
    let scope = if let Some(body) = body
        && function.kind() != "lambda"
    {
        body_scope(
            parsed,
            body,
            module_bindings,
            local_bindings,
            has_os,
            (events, declared),
            outer,
        )
    } else {
        (events, declared)
    };
    scopes.insert(function.id(), scope);
}

pub fn build_python_scopes<'a>(
    parsed: &'a ParsedFile,
    module_bindings: &Bindings,
    local_bindings: &LocalBindings,
    has_os: bool,
    nodes: &NodeCache<'a>,
) -> EnvScopes<'a> {
    let mut scopes: EnvScopes<'a> = FxHashMap::default();
    let (events, declared) = module_scope(parsed, module_bindings, has_os);
    scopes.insert(parsed.root().id(), (events, declared));
    let mut functions: Vec<Node<'a>> = nodes.nodes(PY_FN_KINDS).collect();
    functions.sort_by_key(|function| function.start_byte());
    for function in functions.into_iter().filter(|function| {
        function.kind() != "function_definition" || !parsed.function_name(*function).starts_with("pytest_")
    }) {
        insert_function_scope(&mut scopes, parsed, function, module_bindings, local_bindings, has_os);
    }
    scopes
}
