use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use super::common::{GuardIds, fast_callee};
use super::python_asserts::{PythonCallKind, python_call_kind};
use super::python_scope::{PythonFunctionRecord, PythonScan, ScopeIds, ascend_scope, is_python_leaf, record_function};
use crate::syntax::{Language, ParsedFile};

const ALWAYS_SKIP: &[&str] = &[
    "import_statement",
    "import_from_statement",
    "pass_statement",
    "break_statement",
    "continue_statement",
    "global_statement",
    "nonlocal_statement",
];
const OUTSIDE_FN_SKIP: &[&str] = &[
    "expression_statement",
    "assignment",
    "augmented_assignment",
    "assert_statement",
    "return_statement",
    "raise_statement",
    "delete_statement",
    "type_alias_statement",
];

struct SkipFlags {
    always: Box<[bool]>,
    outside_fn: Box<[bool]>,
}

impl SkipFlags {
    fn mark(ts: &tree_sitter::Language, kinds: &[&str]) -> Box<[bool]> {
        let count = ts.node_kind_count();
        let mut flags = vec![false; count];
        for kind in kinds {
            let id = ts.id_for_node_kind(kind, true) as usize;
            if id < count {
                flags[id] = true;
            }
        }
        flags.into_boxed_slice()
    }

    fn get() -> &'static Self {
        static SKIP: std::sync::LazyLock<SkipFlags> = std::sync::LazyLock::new(|| {
            let ts = Language::Python.ts_language();
            SkipFlags {
                always: SkipFlags::mark(&ts, ALWAYS_SKIP),
                outside_fn: SkipFlags::mark(&ts, OUTSIDE_FN_SKIP),
            }
        });
        &SKIP
    }

    fn should_skip(&self, kind_id: u16, in_function: bool) -> bool {
        let idx = kind_id as usize;
        self.always.get(idx).copied().unwrap_or(false)
            || (!in_function && self.outside_fn.get(idx).copied().unwrap_or(false))
    }
}

fn record_evidence<'a>(
    functions: &mut [PythonFunctionRecord<'a>],
    node: Node<'a>,
    id: u16,
    ids: &ScopeIds,
    fn_stack: &[(usize, usize)],
    depth: usize,
) {
    if fn_stack.is_empty() || (id != ids.assert_stmt && id != ids.call) {
        return;
    }
    let is_assert = id == ids.assert_stmt;
    for &(owner, entry_depth) in fn_stack {
        let target = if is_assert {
            &mut functions[owner].asserts
        } else {
            &mut functions[owner].calls
        };
        target.push((node, depth > entry_depth));
    }
}

struct SinglePassState<'a> {
    stack: Vec<Node<'a>>,
    guard_stack: Vec<bool>,
    fn_stack: Vec<(usize, usize)>,
    guard_depth: usize,
}

impl<'a> SinglePassState<'a> {
    fn new() -> Self {
        Self {
            stack: Vec::with_capacity(32),
            guard_stack: Vec::with_capacity(32),
            fn_stack: Vec::with_capacity(8),
            guard_depth: 0,
        }
    }

    fn descend(&mut self, node: Node<'a>, is_guard: bool, entered_fn: Option<usize>) {
        if let Some(fn_idx) = entered_fn {
            self.fn_stack.push((fn_idx, self.guard_depth));
        }
        self.guard_depth += usize::from(is_guard);
        self.stack.push(node);
        self.guard_stack.push(is_guard);
    }

    fn ascend(&mut self, cursor: &mut tree_sitter::TreeCursor<'_>, fn_id: u16) -> bool {
        ascend_scope(
            cursor,
            &mut self.stack,
            &mut self.guard_stack,
            &mut self.fn_stack,
            &mut self.guard_depth,
            fn_id,
        )
    }
}

pub(super) fn scan_python_single_pass(parsed: &ParsedFile, collect_evidence: bool) -> PythonScan<'_> {
    let (ids, guards, skip) = (ScopeIds::load(), GuardIds::load(Language::Python), SkipFlags::get());
    let mut scan = PythonScan {
        functions: Vec::new(),
        targets: Vec::new(),
        candidates: FxHashSet::default(),
    };
    let (mut cursor, mut state) = (parsed.root().walk(), SinglePassState::new());
    loop {
        let node = cursor.node();
        let (id, in_fn) = (node.kind_id(), !state.fn_stack.is_empty());
        if collect_evidence {
            record_evidence(&mut scan.functions, node, id, &ids, &state.fn_stack, state.guard_depth);
        }
        let entered_fn = (id == ids.function)
            .then(|| record_function(parsed, node, &state.stack, state.fn_stack.len(), &ids, &mut scan));
        if !is_python_leaf(id) && !skip.should_skip(id, in_fn) && cursor.goto_first_child() {
            let is_guard = collect_evidence && in_fn && guards.is_effective_guard(parsed, node, false);
            state.descend(node, is_guard, entered_fn);
        } else if !state.ascend(&mut cursor, ids.function) {
            return scan;
        }
    }
}

fn has_direct_or_mock(
    parsed: &ParsedFile,
    record: &PythonFunctionRecord<'_>,
    pytest_callees: &FxHashSet<String>,
    candidates: &FxHashSet<String>,
) -> bool {
    if !record.asserts.is_empty() {
        return true;
    }
    for &(call, _) in &record.calls {
        let callee = fast_callee(parsed, call);
        if candidates.contains(callee.as_ref()) {
            continue;
        }
        if matches!(
            python_call_kind(callee.as_ref(), pytest_callees),
            Some(PythonCallKind::Direct | PythonCallKind::Mock)
        ) {
            return true;
        }
    }
    false
}

pub(super) fn local_python_helpers(
    parsed: &ParsedFile,
    scan: &PythonScan<'_>,
    pytest_callees: &FxHashSet<String>,
) -> (FxHashSet<String>, FxHashMap<usize, FxHashSet<String>>) {
    let (mut module_helpers, mut class_helpers) =
        (FxHashSet::default(), FxHashMap::<usize, FxHashSet<String>>::default());
    for record in &scan.functions {
        if record.name.is_empty() || record.name.starts_with("test_") {
            continue;
        }
        if !has_direct_or_mock(parsed, record, pytest_callees, &scan.candidates) {
            continue;
        }
        if let Some(class) = record.class {
            class_helpers
                .entry(class.id())
                .or_default()
                .insert(format!("self.{}", record.name));
        } else {
            module_helpers.insert(record.name.to_string());
        }
    }
    (module_helpers, class_helpers)
}
