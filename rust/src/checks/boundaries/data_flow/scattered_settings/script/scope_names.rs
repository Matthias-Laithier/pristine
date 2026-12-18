use super::super::shared::{TimelineEntry, ancestors};
use super::model::{DECLARING_SCOPES, ENV_NONE, NameSet, ScopeTable, ScopeTimeline};
use rustc_hash::FxHashSet;
use tree_sitter::Node;

pub(crate) fn declaring_scope<'tree, 'a>(
    node: Node<'tree>,
    name: &str,
    table: &'a ScopeTable,
) -> Option<(Node<'tree>, &'a ScopeTimeline)> {
    ancestors(node)
        .filter(|scope| DECLARING_SCOPES.contains(&scope.kind()))
        .find_map(|scope| {
            let timeline = table.get(&scope.id())?;
            timeline.declared.contains(name).then_some((scope, timeline))
        })
}

pub(crate) fn record_loop_scoped_clear(
    node: Node<'_>,
    name: &str,
    table: &mut ScopeTable,
    start_byte: usize,
    body: Node<'_>,
) {
    let Some((scope, _)) = declaring_scope(node, name, table) else {
        return;
    };
    let id = scope.id();
    let Some(timeline) = table.get_mut(&id) else {
        return;
    };
    let expiry = Some((body.start_byte(), body.end_byte()));
    timeline
        .events
        .entry(name.to_string())
        .or_default()
        .push((start_byte, expiry, Vec::new(), ENV_NONE));
    timeline
        .procs
        .entry(name.to_string())
        .or_default()
        .push((start_byte, expiry, Vec::new(), false));
}

pub(crate) fn append_to_declaring_scope(
    node: Node<'_>,
    name: &str,
    table: &mut ScopeTable,
    start_byte: usize,
    level: i32,
    is_proc: bool,
) {
    let Some((scope, _)) = declaring_scope(node, name, table) else {
        return;
    };
    let id = scope.id();
    if let Some(timeline) = table.get_mut(&id) {
        timeline.record(node, scope, name, start_byte, level, is_proc);
    }
}

fn entry_above(entries: &[TimelineEntry<i32>], floor: i32) -> bool {
    entries.iter().any(|(_, _, _, level)| *level > floor)
}

fn entry_proven(entries: &[TimelineEntry<bool>]) -> bool {
    entries.iter().any(|(_, _, _, is_proc)| *is_proc)
}

pub(crate) fn has_any_env_vars(table: &ScopeTable) -> bool {
    table.values().any(|timeline| {
        timeline.events.values().any(|entries| entry_above(entries, ENV_NONE))
            || timeline.procs.values().any(|entries| entry_proven(entries))
    })
}

fn collect_timeline_names(timeline: &ScopeTimeline, env_names: &mut NameSet, proc_names: &mut NameSet) {
    env_names.extend(
        timeline
            .events
            .iter()
            .filter(|(_, entries)| entry_above(entries, ENV_NONE))
            .map(|(name, _)| name.clone()),
    );
    proc_names.extend(
        timeline
            .procs
            .iter()
            .filter(|(_, entries)| entry_proven(entries))
            .map(|(name, _)| name.clone()),
    );
}

pub(crate) fn all_script_env_names(table: &ScopeTable) -> (NameSet, NameSet) {
    let mut env_names = FxHashSet::default();
    let mut proc_names = FxHashSet::default();
    for timeline in table.values() {
        collect_timeline_names(timeline, &mut env_names, &mut proc_names);
    }
    (env_names, proc_names)
}

pub(crate) fn is_script_locally_shadowed(node: Node<'_>, name: &str, table: &ScopeTable) -> bool {
    ancestors(node).into_iter().any(|scope| {
        DECLARING_SCOPES.contains(&scope.kind())
            && scope.kind() != "program"
            && table
                .get(&scope.id())
                .is_some_and(|timeline| timeline.declared.contains(name))
    })
}
