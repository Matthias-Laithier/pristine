use std::sync::LazyLock;

use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use super::common::fast_callee;
use crate::syntax::kinds::kind_id_for;
use crate::syntax::{Language, ParsedFile};

const MOCK_ASSERTIONS: &[&str] = &[
    "assert_called",
    "assert_called_once",
    "assert_called_with",
    "assert_called_once_with",
    "assert_any_call",
    "assert_has_calls",
    "assert_not_called",
    "assert_awaited",
    "assert_awaited_once",
    "assert_awaited_with",
    "assert_awaited_once_with",
];

struct AssertIds {
    paren: u16,
    ident: u16,
    true_lit: u16,
    comparison: u16,
    none_lit: u16,
    call: u16,
    is_not: u16,
    eq_op: u16,
    gte_op: u16,
    gt_op: u16,
}

impl AssertIds {
    fn get() -> &'static Self {
        static IDS: LazyLock<AssertIds> = LazyLock::new(|| {
            let ts = Language::Python.ts_language();
            AssertIds {
                paren: kind_id_for(Language::Python, "parenthesized_expression"),
                ident: kind_id_for(Language::Python, "identifier"),
                true_lit: kind_id_for(Language::Python, "true"),
                comparison: kind_id_for(Language::Python, "comparison_operator"),
                none_lit: kind_id_for(Language::Python, "none"),
                call: kind_id_for(Language::Python, "call"),
                is_not: ts.id_for_node_kind("is not", false),
                eq_op: ts.id_for_node_kind("==", false),
                gte_op: ts.id_for_node_kind(">=", false),
                gt_op: ts.id_for_node_kind(">", false),
            }
        });
        &IDS
    }
}

#[derive(Clone, Copy)]
pub(super) enum PythonCallKind {
    Direct,
    Mock,
}

fn insert_pytest_alias(callees: &mut FxHashSet<String>, local: &str, target: &str) {
    if target == "pytest" {
        callees.extend(["raises", "warns", "fail"].map(|m| format!("{local}.{m}")));
    } else if matches!(target, "pytest.raises" | "pytest.warns" | "pytest.fail") {
        callees.insert(local.to_string());
    }
}

pub(super) fn pytest_assertion_callees(bindings: &FxHashMap<String, String>) -> FxHashSet<String> {
    let mut callees = FxHashSet::default();
    if bindings.get("pytest").map_or("pytest", String::as_str) == "pytest" {
        callees.extend(["pytest.raises", "pytest.warns", "pytest.fail"].map(str::to_string));
    }
    for (local, target) in bindings {
        insert_pytest_alias(&mut callees, local, target);
    }
    callees
}

pub(super) fn python_call_kind(callee: &str, pytest_callees: &FxHashSet<String>) -> Option<PythonCallKind> {
    if pytest_callees.contains(callee) {
        return Some(PythonCallKind::Direct);
    }
    if !callee.contains("assert") && !callee.contains("expect") && !callee.ends_with(".fail") {
        return None;
    }
    let method = callee.rsplit('.').next().unwrap_or(callee);
    if MOCK_ASSERTIONS.contains(&method) {
        return Some(PythonCallKind::Mock);
    }
    if callee.starts_with("self.") && (method.starts_with("assert") || method == "fail") {
        return Some(PythonCallKind::Direct);
    }
    let helper = method.trim_start_matches('_');
    (helper.starts_with("assert_") || helper.starts_with("expect_")).then_some(PythonCallKind::Direct)
}

fn single_operator_kind(condition: Node<'_>) -> Option<u16> {
    let mut cursor = condition.walk();
    if !cursor.goto_first_child() {
        return None;
    }
    let mut op = None;
    loop {
        let child = cursor.node();
        if !child.is_named() && op.replace(child.kind_id()).is_some() {
            return None;
        }
        if !cursor.goto_next_sibling() {
            return op;
        }
    }
}

fn eq_ignoring_spaces(text: &str, expected: &str) -> bool {
    text.bytes().filter(|b| *b != b' ').eq(expected.bytes())
}

pub(super) fn is_existence_only_assert(parsed: &ParsedFile, statement: Node<'_>) -> bool {
    let ids = AssertIds::get();
    let Some(mut condition) = statement.named_child(0) else {
        return false;
    };
    while condition.kind_id() == ids.paren && condition.named_child_count() == 1 {
        condition = condition.named_child(0).unwrap_or(condition);
    }
    let cid = condition.kind_id();
    if cid == ids.ident || cid == ids.true_lit {
        return true;
    }
    if cid != ids.comparison || condition.named_child_count() != 2 {
        return false;
    }
    let Some(op) = single_operator_kind(condition) else {
        return false;
    };
    let (Some(left), Some(right)) = (condition.named_child(0), condition.named_child(1)) else {
        return false;
    };
    is_trivial_comparison(parsed, ids, op, left, right)
}

fn is_trivial_comparison(parsed: &ParsedFile, ids: &AssertIds, op: u16, left: Node<'_>, right: Node<'_>) -> bool {
    let (left_id, right_id) = (left.kind_id(), right.kind_id());
    if op == ids.is_not && right_id == ids.none_lit {
        return true;
    }
    if op == ids.eq_op
        && left_id == ids.ident
        && right_id == ids.ident
        && parsed.node_text(left) == parsed.node_text(right)
    {
        return true;
    }
    if left_id != ids.call || fast_callee(parsed, left) != "len" {
        return false;
    }
    let right_text = parsed.node_text(right);
    (op == ids.gte_op && eq_ignoring_spaces(right_text, "0"))
        || (op == ids.gt_op && eq_ignoring_spaces(right_text, "-1"))
}
