use std::borrow::Cow;

use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::{Node, TreeCursor};

use super::common::fast_callee;
use super::script_matchers::{HelperMap, MatcherChain, ScriptCallKind, ScriptIds, chain_from_stack, script_call_kind};
use crate::syntax::ParsedFile;
use crate::syntax::kinds::kind_table;

#[derive(Default)]
pub(super) struct ScriptEvidence<'tree> {
    pub(super) asserting_locals: FxHashSet<String>,
    pub(super) callback_expects: FxHashMap<usize, Vec<(Node<'tree>, MatcherChain<'tree>, bool)>>,
    pub(super) callback_other_nodes: FxHashMap<usize, Vec<(Node<'tree>, bool)>>,
    pub(super) callback_local_calls: FxHashMap<usize, Vec<(Node<'tree>, Cow<'tree, str>, bool)>>,
}

impl<'tree> ScriptEvidence<'tree> {
    fn push_call(
        &mut self,
        cb: usize,
        node: Node<'tree>,
        callee: Cow<'tree, str>,
        kind: ScriptCallKind,
        chain: MatcherChain<'tree>,
        guarded: bool,
    ) {
        match kind {
            ScriptCallKind::Expect => self
                .callback_expects
                .entry(cb)
                .or_default()
                .push((node, chain, guarded)),
            ScriptCallKind::Local => self
                .callback_local_calls
                .entry(cb)
                .or_default()
                .push((node, callee, guarded)),
            ScriptCallKind::Assert | ScriptCallKind::Named => {
                self.callback_other_nodes.entry(cb).or_default().push((node, guarded));
            }
        }
    }
}

struct WalkCtx<'t> {
    nodes: Vec<Node<'t>>,
    guard_flags: Vec<bool>,
    cb_flags: Vec<bool>,
    cb_stack: Vec<(usize, usize)>,
    guard_depth: usize,
}

impl<'t> WalkCtx<'t> {
    fn new() -> Self {
        Self {
            nodes: Vec::with_capacity(32),
            guard_flags: Vec::with_capacity(32),
            cb_flags: Vec::with_capacity(32),
            cb_stack: Vec::with_capacity(4),
            guard_depth: 0,
        }
    }

    fn descend(&mut self, node: Node<'t>, is_guard: bool, is_cb: bool) {
        if is_cb {
            self.cb_stack.push((node.id(), self.guard_depth));
        }
        self.guard_depth += usize::from(is_guard);
        self.nodes.push(node);
        self.guard_flags.push(is_guard);
        self.cb_flags.push(is_cb);
    }

    fn ascend(&mut self, cursor: &mut TreeCursor<'_>) -> bool {
        if self.nodes.is_empty() {
            return false;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return false;
            }
            let is_guard = self.guard_flags.pop().unwrap_or(false);
            let is_cb = self.cb_flags.pop().unwrap_or(false);
            self.nodes.pop();
            if is_cb {
                self.cb_stack.pop();
            }
            self.guard_depth -= usize::from(is_guard);
            if self.nodes.is_empty() {
                return false;
            }
        }
        true
    }
}

fn record_script_call<'t>(
    parsed: &'t ParsedFile,
    node: Node<'t>,
    ctx: &WalkCtx<'t>,
    helper_names: &FxHashSet<&str>,
    ids: &ScriptIds,
    evidence: &mut ScriptEvidence<'t>,
) {
    if node.kind_id() != ids.call {
        return;
    }
    let callee = fast_callee(parsed, node);
    let Some(kind) = script_call_kind(&callee, helper_names) else {
        return;
    };
    let chain = if kind == ScriptCallKind::Expect {
        chain_from_stack(parsed, &ctx.nodes, ids.member, ids.call, ids.property_field)
    } else {
        MatcherChain::default()
    };
    for &(cb, entry) in &ctx.cb_stack {
        evidence.push_call(cb, node, callee.clone(), kind, chain, ctx.guard_depth > entry);
    }
}

fn is_callback_node(
    node: Node<'_>,
    kind_id: u16,
    is_root: bool,
    ids: &ScriptIds,
    callback_ids: &FxHashSet<usize>,
) -> bool {
    is_root || (ids.is_fn_kind(kind_id) && callback_ids.contains(&node.id()))
}

fn walk_callback_subtree<'t>(
    parsed: &'t ParsedFile,
    root: Node<'t>,
    helper_names: &FxHashSet<&str>,
    callback_ids: &FxHashSet<usize>,
    ids: &ScriptIds,
    evidence: &mut ScriptEvidence<'t>,
) {
    let table = kind_table(parsed.language);
    let mut cursor = root.walk();
    let mut ctx = WalkCtx::new();
    loop {
        let node = cursor.node();
        let kind_id = node.kind_id();
        record_script_call(parsed, node, &ctx, helper_names, ids, evidence);
        if !table.is_leaf(kind_id) && cursor.goto_first_child() {
            let is_cb = is_callback_node(node, kind_id, ctx.nodes.is_empty(), ids, callback_ids);
            let is_guard = !ctx.cb_stack.is_empty() && ids.guards.is_effective_guard(parsed, node, true);
            ctx.descend(node, is_guard, is_cb);
        } else if !ctx.ascend(&mut cursor) {
            return;
        }
    }
}

fn mark_asserting_locals<'t>(
    parsed: &'t ParsedFile,
    helpers: &HelperMap<'t>,
    call_id: u16,
    evidence: &mut ScriptEvidence<'t>,
) {
    let called: FxHashSet<&str> = evidence
        .callback_local_calls
        .values()
        .flatten()
        .map(|(_, name, _)| name.as_ref())
        .collect();
    let asserting = called
        .into_iter()
        .filter(|name| helpers.is_asserting(parsed, name, call_id));
    evidence.asserting_locals.extend(asserting.map(str::to_string));
}

pub(super) fn index_script_evidence<'t>(
    parsed: &'t ParsedFile,
    helpers: &HelperMap<'t>,
    top_level_callbacks: &[Node<'t>],
    callback_ids: &FxHashSet<usize>,
) -> ScriptEvidence<'t> {
    let helper_names = helpers.names();
    let ids = ScriptIds::load(parsed.language);
    let mut evidence = ScriptEvidence::default();
    for &cb in top_level_callbacks {
        walk_callback_subtree(parsed, cb, &helper_names, callback_ids, &ids, &mut evidence);
    }
    if !helpers.by_name.is_empty() && !evidence.callback_local_calls.is_empty() {
        mark_asserting_locals(parsed, helpers, ids.call, &mut evidence);
    }
    evidence
}
