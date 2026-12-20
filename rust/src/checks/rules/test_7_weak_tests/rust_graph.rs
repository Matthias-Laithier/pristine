use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use crate::syntax::{Language, ParsedFile, kind_id_for};

#[derive(Clone, Copy)]
pub(super) struct RustAssertIds {
    pub(super) function_item: u16,
    pub(super) macro_invocation: u16,
    pub(super) call_expression: u16,
    pub(super) const_item: u16,
    pub(super) let_declaration: u16,
}

impl RustAssertIds {
    pub(super) fn new() -> Self {
        let lang = Language::Rust;
        Self {
            function_item: kind_id_for(lang, "function_item"),
            macro_invocation: kind_id_for(lang, "macro_invocation"),
            call_expression: kind_id_for(lang, "call_expression"),
            const_item: kind_id_for(lang, "const_item"),
            let_declaration: kind_id_for(lang, "let_declaration"),
        }
    }
}

#[derive(Default)]
pub(super) struct Evidence {
    pub(super) direct: FxHashSet<usize>,
    pub(super) debug_direct: FxHashSet<usize>,
    pub(super) calls: FxHashMap<usize, Vec<usize>>,
    pub(super) scanned: FxHashSet<usize>,
}

pub(super) fn function_names<'a>(parsed: &'a ParsedFile, all_fns: &[Node<'a>]) -> FxHashMap<&'a str, Node<'a>> {
    all_fns
        .iter()
        .copied()
        .filter_map(|function| {
            let name = parsed.text_of(function.child_by_field_name("name")).unwrap_or("");
            (!name.is_empty()).then_some((name, function))
        })
        .collect()
}

pub(super) fn enqueue_callees<'a>(
    owner_id: usize,
    called_names: &[&str],
    names: &FxHashMap<&str, Node<'a>>,
    evidence: &mut Evidence,
    queue: &mut Vec<Node<'a>>,
) {
    let mut resolved = Vec::new();
    for name in called_names {
        let Some(&helper) = names.get(name) else {
            continue;
        };
        resolved.push(helper.id());
        if evidence.scanned.insert(helper.id()) {
            queue.push(helper);
        }
    }
    if !resolved.is_empty() {
        evidence.calls.insert(owner_id, resolved);
    }
}

fn has_asserting_callee(callees: &[usize], asserting: &FxHashSet<usize>) -> bool {
    callees.iter().any(|callee| asserting.contains(callee))
}

pub(super) fn propagate(seeds: &FxHashSet<usize>, calls: &FxHashMap<usize, Vec<usize>>) -> FxHashSet<usize> {
    let mut asserting = seeds.clone();
    loop {
        let newly: Vec<usize> = calls
            .iter()
            .filter(|(owner, _)| !asserting.contains(*owner))
            .filter(|(_, callees)| has_asserting_callee(callees, &asserting))
            .map(|(owner, _)| *owner)
            .collect();
        if newly.is_empty() {
            break;
        }
        asserting.extend(newly);
    }
    asserting
}
