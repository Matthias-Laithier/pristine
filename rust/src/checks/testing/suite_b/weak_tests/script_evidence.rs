use std::borrow::Cow;

use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use crate::syntax::ParsedFile;

const EXPECT_CALLEES: &[&str] = &["expect", "expect.soft", "expect.poll", "expect.element"];

pub(super) type Span = (usize, usize, usize);

#[derive(Clone, Copy, Default)]
pub(super) struct MatcherChain<'a> {
    pub(super) last: &'a str,
    pub(super) negated: bool,
}

pub(super) fn expect_matcher_chain<'tree>(parsed: &'tree ParsedFile, expect_call: Node<'_>) -> MatcherChain<'tree> {
    let mut chain = MatcherChain::default();
    let mut current = expect_call;
    while let Some(member) = current.parent().filter(|parent| parent.kind() == "member_expression") {
        if let Some(property) = member.child_by_field_name("property") {
            chain.last = parsed.node_text(property);
            chain.negated |= chain.last == "not";
        }
        current = member
            .parent()
            .filter(|parent| parent.kind() == "call_expression")
            .unwrap_or(member);
    }
    chain
}

#[derive(Default)]
pub(super) struct ScriptEvidence<'tree> {
    pub(super) asserting_locals: FxHashSet<String>,
    pub(super) callback_expects: FxHashMap<usize, Vec<(Node<'tree>, MatcherChain<'tree>)>>,
    pub(super) callback_other_nodes: FxHashMap<usize, Vec<Node<'tree>>>,
    pub(super) callback_local_calls: FxHashMap<usize, Vec<(Node<'tree>, Cow<'tree, str>)>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ScriptCallKind {
    Expect,
    Assert,
    Named,
    Local,
}

fn is_named_helper(callee: &str) -> bool {
    let name = callee.rsplit('.').next().unwrap_or(callee).trim_start_matches('_');
    ["assert", "expect"]
        .into_iter()
        .any(|prefix| name.starts_with(prefix) && name.len() > prefix.len())
}

pub(super) fn script_call_kind(callee: &str, helper_names: &FxHashSet<&str>) -> Option<ScriptCallKind> {
    if helper_names.contains(callee) {
        return Some(ScriptCallKind::Local);
    }
    if !callee.contains("expect") && !callee.contains("assert") {
        return None;
    }
    if EXPECT_CALLEES.contains(&callee) {
        return Some(ScriptCallKind::Expect);
    }
    if callee == "assert" || callee.starts_with("assert.") {
        return Some(ScriptCallKind::Assert);
    }
    is_named_helper(callee).then_some(ScriptCallKind::Named)
}

#[derive(Default)]
pub(super) struct HelperSpans {
    bodies: FxHashMap<usize, String>,
    spans: Vec<Span>,
}

impl HelperSpans {
    pub(super) fn names(&self) -> FxHashSet<&str> {
        self.bodies.values().map(String::as_str).collect()
    }
}

pub(super) fn candidate_script_helpers(parsed: &ParsedFile) -> HelperSpans {
    let mut helpers = HelperSpans::default();
    for node in parsed.nodes_of(&["function_declaration", "variable_declarator"]) {
        let owner = match node.kind() == "function_declaration" {
            true => Some(node),
            false => node.child_by_field_name("value"),
        };
        let (Some(owner), Some(name)) = (owner, node.child_by_field_name("name")) else {
            continue;
        };
        let callable = matches!(
            owner.kind(),
            "function_declaration" | "arrow_function" | "function_expression"
        );
        if callable && name.kind() == "identifier" {
            helpers.bodies.insert(owner.id(), parsed.node_text(name).to_string());
            helpers.spans.push((owner.id(), owner.start_byte(), owner.end_byte()));
        }
    }
    helpers
}

pub(super) struct ScriptScan<'a, 'tree> {
    parsed: &'tree ParsedFile,
    helpers: &'a HelperSpans,
    callbacks: &'a [Span],
    pub(super) evidence: ScriptEvidence<'tree>,
}

impl<'a, 'tree> ScriptScan<'a, 'tree> {
    pub(super) fn new(parsed: &'tree ParsedFile, helpers: &'a HelperSpans, callbacks: &'a [Span]) -> Self {
        Self {
            parsed,
            helpers,
            callbacks,
            evidence: ScriptEvidence::default(),
        }
    }

    pub(super) fn record(&mut self, call: Node<'tree>, callee: Cow<'tree, str>, kind: ScriptCallKind) {
        if matches!(kind, ScriptCallKind::Expect | ScriptCallKind::Assert) {
            self.mark_helpers(call);
        }
        for &(id, start, end) in self.callbacks {
            if call.start_byte() >= start && call.end_byte() <= end {
                self.push(id, call, callee.clone(), kind);
            }
        }
    }

    fn mark_helpers(&mut self, call: Node<'tree>) {
        let names: Vec<String> = self
            .helpers
            .spans
            .iter()
            .filter(|(_, start, end)| call.start_byte() >= *start && call.end_byte() <= *end)
            .filter_map(|(id, _, _)| self.helpers.bodies.get(id).cloned())
            .collect();
        self.evidence.asserting_locals.extend(names);
    }

    fn push(&mut self, id: usize, call: Node<'tree>, callee: Cow<'tree, str>, kind: ScriptCallKind) {
        match kind {
            ScriptCallKind::Expect => {
                let chain = expect_matcher_chain(self.parsed, call);
                self.evidence
                    .callback_expects
                    .entry(id)
                    .or_default()
                    .push((call, chain));
            }
            ScriptCallKind::Local => self
                .evidence
                .callback_local_calls
                .entry(id)
                .or_default()
                .push((call, callee)),
            ScriptCallKind::Assert | ScriptCallKind::Named => {
                self.evidence.callback_other_nodes.entry(id).or_default().push(call);
            }
        }
    }
}
