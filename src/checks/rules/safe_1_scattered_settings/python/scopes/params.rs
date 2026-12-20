use super::super::flow_sources::is_env_source_expr;
use super::super::syntax::{ParamScope, is_non_mapping_literal, param_env_level, param_infos};
use super::super::types::{Bindings, ENV_NONE, ENV_PROVEN, EnvEvents, OuterState, ParamInfo};
use crate::syntax::ParsedFile;
use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

fn import_shadowed(outer: &OuterState) -> FxHashSet<String> {
    let mut shadowed = outer.1.clone();
    shadowed.extend(outer.0.keys().cloned());
    shadowed
}

fn outer_param_state(outer: &OuterState) -> (FxHashSet<String>, FxHashSet<String>) {
    let proven = outer
        .0
        .iter()
        .filter(|(_, level)| **level == ENV_PROVEN)
        .map(|(variable, _)| variable.clone())
        .collect();
    (proven, import_shadowed(outer))
}

fn param_scope<'tree>(function: Node<'tree>, infos: &[ParamInfo<'tree>]) -> ParamScope {
    if function.kind() == "lambda" {
        return ParamScope::Lambda;
    }
    if infos
        .iter()
        .any(|(name, _, _)| name.as_deref() == Some("start_response"))
    {
        return ParamScope::WsgiHandler;
    }
    ParamScope::Function
}

pub(super) fn seed_fn_params<'tree>(
    parsed: &ParsedFile,
    function: Node<'tree>,
    bindings: &Bindings,
    outer: &OuterState,
    has_os: bool,
) -> (EnvEvents<'tree>, FxHashSet<String>) {
    let mut events: EnvEvents<'tree> = FxHashMap::default();
    let mut declared = FxHashSet::default();
    let infos = param_infos(parsed, function.child_by_field_name("parameters"));
    let scope = param_scope(function, &infos);
    let (proven, import_shadowed) = outer_param_state(outer);
    for (name, annotation, default) in infos {
        let Some(name) = name else {
            continue;
        };
        declared.insert(name.clone());
        if annotation.is_none() && is_non_mapping_literal(default) {
            continue;
        }
        let default_is_env = is_env_source_expr(parsed, default, bindings, &proven, has_os, &import_shadowed);
        let level = param_env_level(&name, annotation.as_deref(), default_is_env, scope);
        if level > ENV_NONE {
            events.insert(name, vec![(0usize, None, Vec::new(), level)]);
        }
    }
    (events, declared)
}
