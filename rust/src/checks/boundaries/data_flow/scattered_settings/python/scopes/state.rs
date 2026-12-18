use super::super::syntax::{block_shadowed_names, is_in_pytest_hook};
use super::super::types::{Bindings, ENV_NONE, ENV_PROVEN, EnvEvents, EnvScopes, LocalBindings, TimelineEntry};
use crate::checks::boundaries::data_flow::scattered_settings::branches::PY_SCOPE_KINDS;
use crate::checks::boundaries::data_flow::scattered_settings::shared::{ancestors, latest_entry_before};
use crate::syntax::ParsedFile;
use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

fn entries_have_env(entries: &[TimelineEntry<i32>]) -> bool {
    entries.iter().any(|(_, _, _, level)| *level > ENV_NONE)
}

pub fn has_any_env_vars(scopes: &EnvScopes<'_>) -> bool {
    scopes
        .values()
        .any(|(events, _)| events.values().any(|entries| entries_have_env(entries)))
}

pub(crate) fn all_python_env_names(
    scopes: &EnvScopes<'_>,
    module_bindings: &Bindings,
    local_bindings: &LocalBindings,
) -> FxHashSet<String> {
    let mut names: FxHashSet<String> = scopes
        .values()
        .flat_map(|(events, _)| events.iter())
        .filter(|(_, entries)| entries_have_env(entries))
        .map(|(name, _)| name.clone())
        .collect();
    let bindings = std::iter::once(module_bindings)
        .chain(local_bindings.values())
        .flat_map(|bindings| bindings.iter());
    names.extend(
        bindings
            .filter(|(_, target)| matches!(target.as_str(), "os.environ" | "os.environb"))
            .map(|(name, _)| name.clone()),
    );
    names
}

pub fn env_state_at(
    parsed: &ParsedFile,
    node: Node<'_>,
    scopes: &EnvScopes<'_>,
) -> (FxHashSet<String>, FxHashSet<String>, FxHashSet<String>) {
    if is_in_pytest_hook(parsed, node) {
        return Default::default();
    }
    let (levels, shadowed) = collect_scope_levels(parsed, node, scopes);
    let active: FxHashSet<String> = levels.keys().cloned().collect();
    let proven: FxHashSet<String> = levels
        .iter()
        .filter(|(_, level)| **level == ENV_PROVEN)
        .map(|(variable, _)| variable.clone())
        .collect();
    let mut all_shadowed = shadowed;
    all_shadowed.extend(active.iter().cloned());
    (active, proven, all_shadowed)
}

fn merge_scope_levels(
    node: Node<'_>,
    events: &EnvEvents<'_>,
    declared: &FxHashSet<String>,
    levels: &mut FxHashMap<String, i32>,
    shadowed: &mut FxHashSet<String>,
    seen: &mut FxHashSet<String>,
    is_module: bool,
) {
    let variables = declared
        .iter()
        .chain(events.keys().filter(|variable| !declared.contains(*variable)));
    for variable in variables {
        if seen.contains(variable) {
            continue;
        }
        let level = events
            .get(variable)
            .map_or(-1, |entries| latest_entry_before(entries, node.start_byte(), -1));
        if level > ENV_NONE {
            levels.insert(variable.clone(), level);
        } else if declared.contains(variable) && (!is_module || level == ENV_NONE) {
            shadowed.insert(variable.clone());
        } else if level != ENV_NONE {
            continue;
        }
        seen.insert(variable.clone());
    }
}

pub(crate) fn collect_scope_levels(
    parsed: &ParsedFile,
    node: Node<'_>,
    scopes: &EnvScopes<'_>,
) -> (FxHashMap<String, i32>, FxHashSet<String>) {
    let mut levels = FxHashMap::default();
    let mut shadowed = block_shadowed_names(parsed, node, false);
    let mut seen = shadowed.clone();
    for scope in ancestors(node).filter(|scope| PY_SCOPE_KINDS.contains(&scope.kind())) {
        if scope.kind() == "function_definition" && parsed.function_name(scope).starts_with("pytest_") {
            return Default::default();
        }
        if let Some((events, declared)) = scopes.get(&scope.id()) {
            merge_scope_levels(
                node,
                events,
                declared,
                &mut levels,
                &mut shadowed,
                &mut seen,
                scope.kind() == "module",
            );
        }
    }
    (levels, shadowed)
}
