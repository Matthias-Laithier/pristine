use super::super::branches::{
    js_body_terminates, js_branch_info, js_branch_node, js_can_cap_branch, js_closure_can_cap, js_finally_has_jump,
    js_try_skips,
};
use super::super::shared::ancestors;
use super::super::shared::{ExpiryRange, SkipRanges, TimelineEntry, branch_clears_or_terminates, cap_branch_entries};
use super::model::ENV_NONE;
use super::model::{ProcEvents, ScopeTimeline};
use crate::clients::script_calls::VAR_SCOPES;
use rustc_hash::FxHashMap;
use tree_sitter::Node;

type EventTrack<T> = FxHashMap<String, Vec<TimelineEntry<T>>>;
pub(crate) fn exhaustive_if_parent<'tree, T: Copy + PartialEq>(
    ancestor: Node<'tree>,
    branch: Node<'tree>,
    entries: &[TimelineEntry<T>],
    cleared: T,
) -> Option<(Node<'tree>, SkipRanges)> {
    if ancestor.kind() == "if_statement" {
        let alternative = ancestor.child_by_field_name("alternative");
        return alternative
            .filter(|alternative| js_body_terminates(Some(*alternative)))
            .map(|_| (ancestor, vec![(branch.end_byte(), ancestor.end_byte())]));
    }
    let parent = ancestor.parent()?;
    if parent.kind() != "if_statement" {
        return None;
    }
    let consequence = parent.child_by_field_name("consequence");
    branch_clears_or_terminates(entries, consequence, cleared, js_body_terminates).then_some((parent, Vec::new()))
}
pub(crate) fn exhaustive_parent<'tree, T: Copy + PartialEq>(
    ancestor: Node<'tree>,
    branch: Node<'tree>,
    entries: &[TimelineEntry<T>],
    cleared: T,
) -> Option<(Node<'tree>, SkipRanges)> {
    match ancestor.kind() {
        "if_statement" | "else_clause" => exhaustive_if_parent(ancestor, branch, entries, cleared),
        "try_statement" => {
            let handler = ancestor.child_by_field_name("handler");
            let ok = !js_finally_has_jump(ancestor)
                && handler.is_none_or(|handler| js_body_terminates(handler.child_by_field_name("body")));
            ok.then(|| (ancestor, js_try_skips(ancestor, true)))
        }
        "catch_clause" => {
            let parent = ancestor.parent()?;
            if parent.kind() != "try_statement" {
                return None;
            }
            let try_body = parent.child_by_field_name("body");
            let ok = !js_finally_has_jump(parent)
                && branch_clears_or_terminates(entries, try_body, cleared, js_body_terminates);
            ok.then(|| (parent, js_try_skips(parent, false)))
        }
        _ => None,
    }
}
fn advance_branch<'tree, T: Copy + PartialEq>(
    positions: (Node<'tree>, Node<'tree>, Node<'tree>),
    current: &mut Node<'tree>,
    entries: &[TimelineEntry<T>],
    cleared: T,
    state: (&mut ExpiryRange, &mut SkipRanges),
) -> Option<(usize, usize)> {
    let (node, owner, ancestor) = positions;
    let (cap_range, skips) = state;
    let branch = js_branch_node(ancestor, current.start_byte())?;
    let branch_range = (branch.start_byte(), branch.end_byte());
    if js_can_cap_branch(ancestor, branch, node.start_byte(), owner) {
        *cap_range = Some(branch_range);
    }
    let Some((promoted, extra_skips)) = exhaustive_parent(ancestor, branch, entries, cleared) else {
        return Some(branch_range);
    };
    *current = promoted;
    skips.extend(extra_skips);
    None
}
pub(crate) fn clear_expiry_and_cap<T: Copy + PartialEq>(
    node: Node<'_>,
    owner: Node<'_>,
    entries: &[TimelineEntry<T>],
    cleared: T,
) -> (ExpiryRange, SkipRanges, ExpiryRange) {
    let mut current = node;
    let mut cap_range: ExpiryRange = None;
    let mut skips: SkipRanges = Vec::new();
    for ancestor in ancestors(node).take_while(|ancestor| *ancestor != owner) {
        if VAR_SCOPES.contains(&ancestor.kind()) {
            let closure = (ancestor.start_byte(), ancestor.end_byte());
            let cap = js_closure_can_cap(node, ancestor).then_some(closure);
            return (Some(closure), skips, cap);
        }
        let step = advance_branch(
            (node, owner, ancestor),
            &mut current,
            entries,
            cleared,
            (&mut cap_range, &mut skips),
        );
        if let Some(range) = step {
            return (Some(range), skips, cap_range);
        }
    }
    (None, skips, cap_range)
}
fn clear_entries<T: Copy + PartialEq>(
    track: &mut EventTrack<T>,
    node: Node<'_>,
    owner: Node<'_>,
    name: &str,
    cleared: T,
) -> (ExpiryRange, SkipRanges) {
    let mut entries = track.remove(name).unwrap_or_default();
    let (expiry, skips, cap) = clear_expiry_and_cap(node, owner, &entries, cleared);
    if cap.is_some() {
        entries = cap_branch_entries(&entries, cap, node.end_byte());
    }
    track.insert(name.to_string(), entries);
    (expiry, skips)
}
fn update_procs(
    procs: &mut ProcEvents,
    node: Node<'_>,
    owner: Node<'_>,
    name: &str,
    branch_meta: (ExpiryRange, SkipRanges),
    is_proc: bool,
) -> (ExpiryRange, SkipRanges) {
    if is_proc {
        branch_meta
    } else {
        clear_entries(procs, node, owner, name, false)
    }
}
impl ScopeTimeline {
    fn record_event_level(
        &mut self,
        node: Node<'_>,
        owner: Node<'_>,
        name: &str,
        start: usize,
        level: i32,
        branch_meta: &(ExpiryRange, SkipRanges),
    ) {
        let (expiry, skips) = if level == ENV_NONE {
            clear_entries(&mut self.events, node, owner, name, ENV_NONE)
        } else {
            branch_meta.clone()
        };
        self.events
            .entry(name.to_string())
            .or_default()
            .push((start, expiry, skips, level));
    }

    pub(crate) fn record(
        &mut self,
        node: Node<'_>,
        owner: Node<'_>,
        name: &str,
        start: usize,
        level: i32,
        is_proc: bool,
    ) {
        let track_event = level != ENV_NONE || self.events.contains_key(name);
        let track_proc = is_proc || self.procs.contains_key(name);
        if !track_event && !track_proc {
            return;
        }
        let branch_meta = js_branch_info(node, owner);
        if track_event {
            self.record_event_level(node, owner, name, start, level, &branch_meta);
        }
        if track_proc {
            let (expiry, skips) = update_procs(&mut self.procs, node, owner, name, branch_meta, is_proc);
            self.procs
                .entry(name.to_string())
                .or_default()
                .push((start, expiry, skips, is_proc));
        }
    }
}
