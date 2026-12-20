use tree_sitter::{Node, TreeCursor};

use super::rust_assertions::{AssertionKind, LocalMacros, call_name, node_assertion_kind};
use super::rust_graph::{Evidence, RustAssertIds, enqueue_callees, function_names, propagate};
use crate::syntax::ParsedFile;

struct ScanCtx<'a> {
    parsed: &'a ParsedFile,
    ids: RustAssertIds,
    local_macros: LocalMacros<'a>,
    has_trybuild: bool,
}

#[derive(Default)]
struct FunctionScan<'a> {
    active: bool,
    debug: bool,
    called_names: Vec<&'a str>,
}

fn advance_within(cursor: &mut TreeCursor<'_>, root_id: usize, descend: bool) -> bool {
    if descend && cursor.goto_first_child() {
        return true;
    }
    loop {
        if cursor.goto_next_sibling() {
            return true;
        }
        if !cursor.goto_parent() || cursor.node().id() == root_id {
            return false;
        }
    }
}

fn inspect_node<'a>(ctx: &ScanCtx<'a>, node: Node<'_>, kind_id: u16, scan: &mut FunctionScan<'a>) -> bool {
    let ids = ctx.ids;
    if kind_id != ids.macro_invocation
        && kind_id != ids.call_expression
        && kind_id != ids.const_item
        && kind_id != ids.let_declaration
    {
        return false;
    }
    match node_assertion_kind(ctx.parsed, node, kind_id, ids, &ctx.local_macros, ctx.has_trybuild) {
        AssertionKind::Active => {
            scan.active = true;
            return true;
        }
        AssertionKind::DebugOnly => scan.debug = true,
        AssertionKind::None if kind_id == ids.call_expression => {
            if let Some(name) = call_name(ctx.parsed, node) {
                scan.called_names.push(name);
            }
        }
        AssertionKind::None => {}
    }
    false
}

fn scan_function<'a>(ctx: &ScanCtx<'a>, function: Node<'_>) -> FunctionScan<'a> {
    let mut scan = FunctionScan::default();
    let mut cursor = function.walk();
    if !cursor.goto_first_child() {
        return scan;
    }
    let root_id = function.id();
    let fn_id = ctx.ids.function_item;
    let macro_id = ctx.ids.macro_invocation;
    loop {
        let node = cursor.node();
        let named = node.is_named();
        let kind_id = if named { node.kind_id() } else { 0 };
        if named && kind_id != fn_id && inspect_node(ctx, node, kind_id, &mut scan) {
            return scan;
        }
        let descend = named && kind_id != fn_id && kind_id != macro_id && node.named_child_count() > 0;
        if !advance_within(&mut cursor, root_id, descend) {
            return scan;
        }
    }
}

fn resolve_helpers<'a>(
    ctx: &ScanCtx<'a>,
    unresolved: &[(Node<'a>, Vec<&'a str>)],
    all_fns: &[Node<'a>],
    evidence: &mut Evidence,
) {
    let names = function_names(ctx.parsed, all_fns);
    let mut queue: Vec<Node<'a>> = Vec::new();
    for (test, called_names) in unresolved {
        enqueue_callees(test.id(), called_names, &names, evidence, &mut queue);
    }
    while let Some(helper) = queue.pop() {
        let scan = scan_function(ctx, helper);
        if scan.active {
            evidence.direct.insert(helper.id());
            continue;
        }
        if scan.debug {
            evidence.debug_direct.insert(helper.id());
        }
        enqueue_callees(helper.id(), &scan.called_names, &names, evidence, &mut queue);
    }
}

fn scan_tests<'a>(ctx: &ScanCtx<'a>, tests: Vec<Node<'a>>, evidence: &mut Evidence) -> Vec<(Node<'a>, Vec<&'a str>)> {
    let mut unresolved = Vec::new();
    for function in tests {
        evidence.scanned.insert(function.id());
        let scan = scan_function(ctx, function);
        if scan.active {
            evidence.direct.insert(function.id());
            continue;
        }
        if scan.debug {
            evidence.debug_direct.insert(function.id());
        }
        unresolved.push((function, scan.called_names));
    }
    unresolved
}

pub(super) fn find_weak_tests<'a>(
    parsed: &'a ParsedFile,
    tests: Vec<Node<'a>>,
    local_macros: LocalMacros<'a>,
    all_fns: &[Node<'a>],
) -> Vec<(Node<'a>, bool)> {
    let ctx = ScanCtx {
        parsed,
        ids: RustAssertIds::new(),
        local_macros,
        has_trybuild: parsed.text.contains("trybuild"),
    };
    let mut evidence = Evidence::default();
    let unresolved = scan_tests(&ctx, tests, &mut evidence);
    if unresolved.is_empty() {
        return Vec::new();
    }
    resolve_helpers(&ctx, &unresolved, all_fns, &mut evidence);
    let active = propagate(&evidence.direct, &evidence.calls);
    let debug = propagate(&evidence.debug_direct, &evidence.calls);
    unresolved
        .into_iter()
        .filter(|(function, _)| !active.contains(&function.id()))
        .map(|(function, _)| (function, debug.contains(&function.id())))
        .collect()
}
