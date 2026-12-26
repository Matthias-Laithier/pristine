use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::{Node, TreeCursor};

use super::common::fast_callee;
use crate::clients::syntax::qualified_callee;
use crate::syntax::fields::{FieldIds, child_by_field_id, field_ids};
use crate::syntax::kinds::{kind_id_for, kind_table};
use crate::syntax::{Language, ParsedFile};

const FIXTURES: &[&str] = &["pytest.fixture", "pytest_asyncio.fixture"];

pub(super) struct PythonFunctionRecord<'tree> {
    pub(super) name: &'tree str,
    pub(super) class: Option<Node<'tree>>,
    pub(super) asserts: Vec<(Node<'tree>, bool)>,
    pub(super) calls: Vec<(Node<'tree>, bool)>,
}

pub(super) type PythonTarget<'tree> = (usize, Node<'tree>, &'tree str, Option<Node<'tree>>, Option<Node<'tree>>);

pub(super) struct PythonScan<'tree> {
    pub(super) functions: Vec<PythonFunctionRecord<'tree>>,
    pub(super) targets: Vec<PythonTarget<'tree>>,
    pub(super) candidates: FxHashSet<String>,
}

pub(super) struct ScopeIds {
    pub(super) function: u16,
    pub(super) decorated: u16,
    pub(super) module: u16,
    pub(super) block: u16,
    pub(super) class: u16,
    pub(super) assert_stmt: u16,
    pub(super) call: u16,
    pub(super) fields: &'static FieldIds,
}

impl ScopeIds {
    pub(super) fn load() -> Self {
        Self {
            function: kind_id_for(Language::Python, "function_definition"),
            decorated: kind_id_for(Language::Python, "decorated_definition"),
            module: kind_id_for(Language::Python, "module"),
            block: kind_id_for(Language::Python, "block"),
            class: kind_id_for(Language::Python, "class_definition"),
            assert_stmt: kind_id_for(Language::Python, "assert_statement"),
            call: kind_id_for(Language::Python, "call"),
            fields: field_ids(Language::Python),
        }
    }
}

pub(super) fn python_candidate(parsed: &ParsedFile) -> bool {
    let Some(name) = parsed.pure_path().file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    (name.starts_with("test_") || name.ends_with("_test.py")) && parsed.text.contains("test_")
}

fn is_test_class(parsed: &ParsedFile, class: Node<'_>, fields: &FieldIds) -> bool {
    let name = parsed.text_of(child_by_field_id(class, fields.name)).unwrap_or("");
    name.starts_with("Test") || name.ends_with("TestCase")
}

fn candidate_name(name: &str, class: Option<Node<'_>>) -> String {
    match class {
        Some(_) => format!("self.{name}"),
        None => name.to_string(),
    }
}

fn enclosing_from_stack<'tree>(
    stack: &[Node<'tree>],
    ids: &ScopeIds,
) -> (Option<Node<'tree>>, Option<Node<'tree>>, bool) {
    let decorated = stack.last().copied().filter(|p| p.kind_id() == ids.decorated);
    let stmt_idx = stack.len().saturating_sub(usize::from(decorated.is_some()));
    let stmt_parent = stmt_idx.checked_sub(1).map(|i| stack[i]);
    let is_module = stmt_parent.is_some_and(|p| p.kind_id() == ids.module);
    let class = stmt_parent
        .filter(|p| p.kind_id() == ids.block)
        .and_then(|_| stmt_idx.checked_sub(2).map(|i| stack[i]))
        .filter(|owner| owner.kind_id() == ids.class);
    (decorated, class, is_module)
}

pub(super) fn record_function<'tree>(
    parsed: &'tree ParsedFile,
    node: Node<'tree>,
    stack: &[Node<'tree>],
    fn_depth: usize,
    ids: &ScopeIds,
    scan: &mut PythonScan<'tree>,
) -> usize {
    let name = parsed.text_of(child_by_field_id(node, ids.fields.name)).unwrap_or("");
    let (decorated, class, is_module) = enclosing_from_stack(stack, ids);
    let fn_idx = scan.functions.len();
    scan.functions.push(PythonFunctionRecord {
        name,
        class,
        asserts: Vec::new(),
        calls: Vec::new(),
    });
    if !name.is_empty() && !name.starts_with("test_") {
        scan.candidates.insert(candidate_name(name, class));
    } else if is_module && name.starts_with("test_") {
        scan.targets.push((fn_idx, node, name, None, decorated));
    } else if fn_depth == 0
        && name.starts_with("test_")
        && let Some(class) = class.filter(|c| is_test_class(parsed, *c, ids.fields))
    {
        scan.targets.push((fn_idx, node, name, Some(class), decorated));
    }
    fn_idx
}

pub(super) fn ascend_scope(
    cursor: &mut TreeCursor<'_>,
    stack: &mut Vec<Node<'_>>,
    guard_stack: &mut Vec<bool>,
    fn_stack: &mut Vec<(usize, usize)>,
    guard_depth: &mut usize,
    fn_id: u16,
) -> bool {
    while !cursor.goto_next_sibling() {
        if !cursor.goto_parent() {
            return false;
        }
        if let Some(popped) = stack.pop()
            && popped.kind_id() == fn_id
        {
            fn_stack.pop();
        }
        if let Some(was_guard) = guard_stack.pop() {
            *guard_depth -= usize::from(was_guard);
        }
    }
    true
}

pub(super) fn is_fixture_decorated(
    parsed: &ParsedFile,
    decorated: Option<Node<'_>>,
    bindings: &FxHashMap<String, String>,
) -> bool {
    let Some(parent) = decorated else {
        return false;
    };
    let decorator_id = kind_id_for(Language::Python, "decorator");
    let mut cursor = parent.walk();
    if !cursor.goto_first_child() {
        return false;
    }
    loop {
        let child = cursor.node();
        if child.kind_id() == decorator_id
            && let Some(expression) = child.named_child(0)
            && is_fixture_decorator(parsed, expression, bindings)
        {
            return true;
        }
        if !cursor.goto_next_sibling() {
            return false;
        }
    }
}

fn is_fixture_decorator(parsed: &ParsedFile, expression: Node<'_>, bindings: &FxHashMap<String, String>) -> bool {
    let raw = match expression.kind_id() == kind_id_for(Language::Python, "call") {
        true => fast_callee(parsed, expression).into_owned(),
        false => parsed.node_text(expression).to_string(),
    };
    let qualified = qualified_callee(&raw, bindings);
    let resolved = qualified.as_deref().unwrap_or(&raw);
    FIXTURES.contains(&resolved) || raw.rsplit('.').next() == Some("fixture")
}

pub(super) fn is_python_leaf(id: u16) -> bool {
    kind_table(Language::Python).is_leaf(id)
}
