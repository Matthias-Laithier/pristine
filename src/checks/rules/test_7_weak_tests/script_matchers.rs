use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use super::common::fast_callee;
use crate::syntax::ParsedFile;
use crate::syntax::fields::{child_by_field_id, field_ids};
use crate::syntax::kinds::{kind_id_for, kind_table};

const EXPECT_CALLEES: &[&str] = &["expect", "expect.soft", "expect.poll", "expect.element"];

#[derive(Clone, Copy, Default)]
pub(super) struct MatcherChain<'a> {
    pub(super) last: &'a str,
    pub(super) negated: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ScriptCallKind {
    Expect,
    Assert,
    Named,
    Local,
}

pub(super) fn chain_from_stack<'t>(
    parsed: &'t ParsedFile,
    stack: &[Node<'t>],
    member_id: u16,
    call_id: u16,
    property_field: Option<u16>,
) -> MatcherChain<'t> {
    let mut chain = MatcherChain::default();
    let mut idx = stack.len();
    while idx > 0 {
        let member = stack[idx - 1];
        if member.kind_id() != member_id {
            break;
        }
        if let Some(id) = property_field
            && let Some(property) = member.child_by_field_id(id)
        {
            chain.last = parsed.node_text(property);
            chain.negated |= chain.last == "not";
        }
        idx -= 1;
        if idx > 0 && stack[idx - 1].kind_id() == call_id {
            idx -= 1;
        }
    }
    chain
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
pub(super) struct HelperMap<'tree> {
    pub(super) by_name: FxHashMap<&'tree str, Vec<Node<'tree>>>,
}

impl<'tree> HelperMap<'tree> {
    pub(super) fn names(&self) -> FxHashSet<&'tree str> {
        self.by_name.keys().copied().collect()
    }

    pub(super) fn is_asserting(&self, parsed: &ParsedFile, name: &str, call_id: u16) -> bool {
        self.by_name.get(name).is_some_and(|bodies| {
            bodies
                .iter()
                .any(|body| body_has_expect_or_assert(parsed, *body, call_id))
        })
    }
}

fn is_assert_or_expect_call(parsed: &ParsedFile, node: Node<'_>) -> bool {
    let callee = fast_callee(parsed, node);
    matches!(
        script_call_kind(callee.as_ref(), &FxHashSet::default()),
        Some(ScriptCallKind::Expect | ScriptCallKind::Assert)
    )
}

fn ascend_bounded(cursor: &mut tree_sitter::TreeCursor<'_>, depth: &mut usize) -> bool {
    while *depth > 0 {
        if cursor.goto_next_sibling() {
            return true;
        }
        if !cursor.goto_parent() {
            return false;
        }
        *depth -= 1;
    }
    false
}

pub(super) fn body_has_expect_or_assert(parsed: &ParsedFile, body: Node<'_>, call_id: u16) -> bool {
    let table = kind_table(parsed.language);
    let mut cursor = body.walk();
    let mut depth = 0usize;
    loop {
        let node = cursor.node();
        let kind_id = node.kind_id();
        if kind_id == call_id && is_assert_or_expect_call(parsed, node) {
            return true;
        }
        if !table.is_leaf(kind_id) && cursor.goto_first_child() {
            depth += 1;
        } else if !ascend_bounded(&mut cursor, &mut depth) {
            return false;
        }
    }
}

pub(super) struct ScriptIds {
    pub(super) call: u16,
    pub(super) member: u16,
    arrow: u16,
    fn_expr: u16,
    fn_decl: u16,
    pub(super) property_field: Option<u16>,
    pub(super) guards: super::common::GuardIds,
}

impl ScriptIds {
    pub(super) fn load(language: crate::syntax::Language) -> Self {
        Self {
            call: kind_id_for(language, "call_expression"),
            member: kind_id_for(language, "member_expression"),
            arrow: kind_id_for(language, "arrow_function"),
            fn_expr: kind_id_for(language, "function_expression"),
            fn_decl: kind_id_for(language, "function_declaration"),
            property_field: language
                .ts_language()
                .field_id_for_name("property")
                .map(std::num::NonZeroU16::get),
            guards: super::common::GuardIds::load(language),
        }
    }

    pub(super) fn is_fn_kind(&self, id: u16) -> bool {
        id == self.arrow || id == self.fn_expr || id == self.fn_decl
    }
}

pub(super) fn candidate_script_helpers_from<'tree>(
    parsed: &'tree ParsedFile,
    nodes: &[Node<'tree>],
) -> HelperMap<'tree> {
    let mut helpers = HelperMap::default();
    let fields = field_ids(parsed.language);
    let (fn_decl, arrow) = (
        kind_id_for(parsed.language, "function_declaration"),
        kind_id_for(parsed.language, "arrow_function"),
    );
    let (fn_expr, ident) = (
        kind_id_for(parsed.language, "function_expression"),
        kind_id_for(parsed.language, "identifier"),
    );
    for &node in nodes {
        let owner = if node.kind_id() == fn_decl {
            Some(node)
        } else {
            child_by_field_id(node, fields.value)
        };
        let (Some(owner), Some(name)) = (owner, child_by_field_id(node, fields.name)) else {
            continue;
        };
        let ok = owner.kind_id();
        if (ok == fn_decl || ok == arrow || ok == fn_expr) && name.kind_id() == ident {
            helpers.by_name.entry(parsed.node_text(name)).or_default().push(owner);
        }
    }
    helpers
}
