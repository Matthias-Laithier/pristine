use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use super::common::fast_callee;
use crate::syntax::ParsedFile;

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

#[derive(Default)]
pub(super) struct PythonEvidence<'tree> {
    pub(super) asserts: FxHashMap<usize, Vec<Node<'tree>>>,
    pub(super) direct: FxHashMap<usize, Vec<Node<'tree>>>,
    pub(super) mocks: FxHashMap<usize, Vec<Node<'tree>>>,
    pub(super) helpers: FxHashMap<usize, Vec<Node<'tree>>>,
}

pub(super) fn for_each_enclosing_function(node: Node<'_>, mut visit: impl FnMut(usize)) {
    let mut current = node.parent();
    while let Some(parent) = current {
        if parent.kind() == "function_definition" {
            visit(parent.id());
        }
        current = parent.parent();
    }
}

pub(super) fn direct_enclosing_class<'tree>(function: Node<'tree>) -> Option<Node<'tree>> {
    let statement = function
        .parent()
        .filter(|parent| parent.kind() == "decorated_definition")
        .unwrap_or(function);
    let body = statement.parent().filter(|body| body.kind() == "block")?;
    body.parent().filter(|owner| owner.kind() == "class_definition")
}

pub(super) fn pytest_assertion_callees(bindings: &FxHashMap<String, String>) -> FxHashSet<String> {
    let mut callees = FxHashSet::default();
    if bindings.get("pytest").map_or("pytest", String::as_str) == "pytest" {
        callees.extend(["pytest.raises", "pytest.warns", "pytest.fail"].map(str::to_string));
    }
    for (local, target) in bindings {
        if target == "pytest" {
            callees.extend([
                format!("{local}.raises"),
                format!("{local}.warns"),
                format!("{local}.fail"),
            ]);
        } else if matches!(target.as_str(), "pytest.raises" | "pytest.warns" | "pytest.fail") {
            callees.insert(local.clone());
        }
    }
    callees
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PythonCallKind {
    Direct,
    Mock,
}

fn is_mock_assertion(method: &str) -> bool {
    MOCK_ASSERTIONS.contains(&method)
}

fn python_call_kind(callee: &str, pytest_callees: &FxHashSet<String>) -> Option<PythonCallKind> {
    if pytest_callees.contains(callee) {
        return Some(PythonCallKind::Direct);
    }
    if !callee.contains("assert") && !callee.contains("expect") && !callee.ends_with(".fail") {
        return None;
    }
    let method = callee.rsplit('.').next().unwrap_or(callee);
    if is_mock_assertion(method) {
        return Some(PythonCallKind::Mock);
    }
    if callee.starts_with("self.") && (method.starts_with("assert") || method == "fail") {
        return Some(PythonCallKind::Direct);
    }
    let helper = method.trim_start_matches('_');
    (helper.starts_with("assert_") || helper.starts_with("expect_")).then_some(PythonCallKind::Direct)
}

fn record<'tree>(
    evidence: &mut PythonEvidence<'tree>,
    call: Node<'tree>,
    callee: &str,
    pytest_callees: &FxHashSet<String>,
    candidates: &FxHashSet<String>,
) {
    let bucket = match candidates.contains(callee) {
        true => &mut evidence.helpers,
        false => match python_call_kind(callee, pytest_callees) {
            Some(PythonCallKind::Direct) => &mut evidence.direct,
            Some(PythonCallKind::Mock) => &mut evidence.mocks,
            None => return,
        },
    };
    for_each_enclosing_function(call, |owner| bucket.entry(owner).or_default().push(call));
}

pub(super) fn index_python_evidence<'tree>(
    parsed: &'tree ParsedFile,
    pytest_callees: &FxHashSet<String>,
    candidates: &FxHashSet<String>,
) -> PythonEvidence<'tree> {
    let mut evidence = PythonEvidence::default();
    for statement in parsed.nodes_of(&["assert_statement"]) {
        for_each_enclosing_function(statement, |owner| {
            evidence.asserts.entry(owner).or_default().push(statement);
        });
    }
    for call in parsed.nodes_of(&["call"]) {
        record(
            &mut evidence,
            call,
            &fast_callee(parsed, call),
            pytest_callees,
            candidates,
        );
    }
    evidence
}

pub(super) fn local_python_helpers<'tree>(
    functions: &[(Node<'tree>, &'tree str)],
    evidence: &PythonEvidence<'tree>,
) -> (FxHashSet<String>, FxHashMap<usize, FxHashSet<String>>) {
    let mut module_helpers = FxHashSet::default();
    let mut class_helpers: FxHashMap<usize, FxHashSet<String>> = FxHashMap::default();
    for (function, name) in functions {
        let id = function.id();
        let asserting =
            evidence.asserts.contains_key(&id) || evidence.direct.contains_key(&id) || evidence.mocks.contains_key(&id);
        if name.is_empty() || name.starts_with("test_") || !asserting {
            continue;
        }
        if let Some(class) = direct_enclosing_class(*function) {
            class_helpers
                .entry(class.id())
                .or_default()
                .insert(format!("self.{name}"));
        } else {
            module_helpers.insert((*name).to_string());
        }
    }
    (module_helpers, class_helpers)
}

pub(super) fn is_existence_only_assert(parsed: &ParsedFile, statement: Node<'_>) -> bool {
    let Some(mut condition) = statement.named_child(0) else {
        return false;
    };
    while condition.kind() == "parenthesized_expression" && condition.named_child_count() == 1 {
        condition = condition.named_child(0).unwrap_or(condition);
    }
    if matches!(condition.kind(), "identifier" | "true") {
        return true;
    }
    if condition.kind() != "comparison_operator" || condition.named_child_count() != 2 {
        return false;
    }
    let mut cursor = condition.walk();
    let operators: Vec<&str> = condition
        .children(&mut cursor)
        .filter(|child| !child.is_named())
        .map(|child| child.kind())
        .collect();
    let (Some(left), Some(right)) = (condition.named_child(0), condition.named_child(1)) else {
        return false;
    };
    is_trivial_comparison(parsed, &operators, left, right)
}

fn is_trivial_comparison(parsed: &ParsedFile, operators: &[&str], left: Node<'_>, right: Node<'_>) -> bool {
    let identity = operators == ["is not"] && right.kind() == "none";
    let repeated = operators == ["=="]
        && left.kind() == "identifier"
        && right.kind() == "identifier"
        && parsed.node_text(left) == parsed.node_text(right);
    if identity || repeated {
        return true;
    }
    if left.kind() != "call" || fast_callee(parsed, left) != "len" {
        return false;
    }
    let right = parsed.node_text(right).replace(' ', "");
    (operators == [">="] && right == "0") || (operators == [">"] && right == "-1")
}
