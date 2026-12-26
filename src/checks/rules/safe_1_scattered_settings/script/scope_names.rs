use super::super::shared::{TimelineEntry, ancestors};
use super::imports::owner_scope;
use super::model::{ENV_NONE, NameSet, ScopeTable, ScopeTimeline};
use crate::checks::rules::safe_1_scattered_settings::shared::NodeCache;
use crate::clients::script_calls::bound_names;
use crate::syntax::fields::{child_by_field_id, field_ids};
use crate::syntax::{FUNCTION_KINDS, ParsedFile};
use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

pub(crate) fn declaring_scope<'tree, 'a>(
    node: Node<'tree>,
    name: &str,
    table: &'a ScopeTable,
) -> Option<(Node<'tree>, &'a ScopeTimeline)> {
    ancestors(node).find_map(|scope| {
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
    ancestors(node).any(|scope| {
        let Some(timeline) = table.get(&scope.id()) else {
            return false;
        };
        timeline.declared.contains(name) && scope.kind() != "program"
    })
}

fn declaration_target<'tree>(parsed: &ParsedFile, scope: Node<'tree>) -> Option<Node<'tree>> {
    let fields = field_ids(parsed.language);
    let kind = parsed.kind_of(scope);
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

pub(crate) fn seed_scope_declarations(parsed: &ParsedFile, table: &mut ScopeTable, scope: Node<'_>) {
    let for_kind = if parsed.kind_of(scope) == "for_in_statement" {
        parsed.text_of(child_by_field_id(scope, field_ids(parsed.language).kind))
    } else {
        Some("")
    };
    let owner = if for_kind == Some("var") {
        owner_scope(scope, true)
    } else {
        for_kind.map(|_| scope)
    };
    if let Some(timeline) = owner.and_then(|owner| table.get_mut(&owner.id())) {
        timeline
            .declared
            .extend(bound_names(parsed, declaration_target(parsed, scope)));
    }
}

pub(crate) fn seed_variable_names<'tree>(
    parsed: &ParsedFile,
    table: &mut ScopeTable,
    nodes: &NodeCache<'tree>,
) -> FxHashMap<usize, Node<'tree>> {
    let name_field = field_ids(parsed.language).name;
    let mut owners = FxHashMap::default();
    for declaration in nodes.nodes(&["variable_declarator"]) {
        let is_var = declaration
            .parent()
            .is_some_and(|parent| parsed.kind_of(parent) == "variable_declaration");
        let Some(owner) = owner_scope(declaration, is_var) else {
            continue;
        };
        owners.insert(declaration.id(), owner);
        if let Some(timeline) = table.get_mut(&owner.id()) {
            timeline
                .declared
                .extend(bound_names(parsed, child_by_field_id(declaration, name_field)));
        }
    }
    owners
}

pub(crate) fn seed_named_declarations(parsed: &ParsedFile, table: &mut ScopeTable, nodes: &NodeCache<'_>) {
    let name_field = field_ids(parsed.language).name;
    for named in nodes.nodes(&["function_declaration", "class_declaration"]) {
        let Some(timeline) = owner_scope(named, false).and_then(|owner| table.get_mut(&owner.id())) else {
            continue;
        };
        timeline
            .declared
            .extend(bound_names(parsed, child_by_field_id(named, name_field)));
    }
}
