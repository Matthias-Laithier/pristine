use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use super::common::fast_callee;
use super::python_evidence::direct_enclosing_class;
use crate::clients::syntax::qualified_callee;
use crate::syntax::python_scopes::ancestors;
use crate::syntax::{ParsedFile, named_children};

const FIXTURES: &[&str] = &["pytest.fixture", "pytest_asyncio.fixture"];

pub(super) type PythonTarget<'tree> = (Node<'tree>, &'tree str, Option<Node<'tree>>);

pub(super) struct PythonScan<'tree> {
    pub(super) targets: Vec<PythonTarget<'tree>>,
    pub(super) candidates: FxHashSet<String>,
}

pub(super) fn python_candidate(parsed: &ParsedFile) -> bool {
    let Some(name) = parsed.pure_path().file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    (name.starts_with("test_") || name.ends_with("_test.py")) && parsed.text.contains("test_")
}

pub(super) fn python_functions<'a>(parsed: &'a ParsedFile) -> Vec<(Node<'a>, &'a str)> {
    let mut functions: Vec<(Node<'a>, &'a str)> = Vec::new();
    for function in parsed.nodes_of(&["function_definition"]) {
        let name = parsed.text_of(function.child_by_field_name("name")).unwrap_or("");
        functions.push((function, name));
    }
    functions
}

fn is_test_class(parsed: &ParsedFile, class: Node<'_>) -> bool {
    let name = parsed.text_of(class.child_by_field_name("name")).unwrap_or("");
    name.starts_with("Test") || name.ends_with("TestCase")
}

fn test_owner<'tree>(parsed: &ParsedFile, function: Node<'tree>, name: &str) -> Option<Option<Node<'tree>>> {
    if !name.starts_with("test_") {
        return None;
    }
    let parent = function
        .parent()
        .filter(|parent| parent.kind() == "decorated_definition");
    if parent
        .unwrap_or(function)
        .parent()
        .is_some_and(|owner| owner.kind() == "module")
    {
        return Some(None);
    }
    let class = direct_enclosing_class(function).filter(|class| is_test_class(parsed, *class))?;
    for holder in ancestors(class) {
        if holder.kind() == "function_definition" {
            return None;
        }
    }
    Some(Some(class))
}

fn candidate_name(name: &str, class: Option<Node<'_>>) -> String {
    match class {
        Some(_) => format!("self.{name}"),
        None => name.to_string(),
    }
}

pub(super) fn scan_python<'tree>(parsed: &ParsedFile, functions: &[(Node<'tree>, &'tree str)]) -> PythonScan<'tree> {
    let mut scan = PythonScan {
        targets: Vec::new(),
        candidates: FxHashSet::default(),
    };
    for (function, name) in functions {
        let class = direct_enclosing_class(*function);
        if !name.is_empty() && !name.starts_with("test_") {
            scan.candidates.insert(candidate_name(name, class));
        }
        if let Some(class) = test_owner(parsed, *function, name) {
            scan.targets.push((*function, *name, class));
        }
    }
    scan
}

pub(super) fn is_fixture_decorated(
    parsed: &ParsedFile,
    function: Node<'_>,
    bindings: &FxHashMap<String, String>,
) -> bool {
    let parent = function
        .parent()
        .filter(|parent| parent.kind() == "decorated_definition");
    let Some(parent) = parent else {
        return false;
    };
    for child in named_children(parent) {
        if child.kind() != "decorator" || child.named_child_count() == 0 {
            continue;
        }
        if let Some(expression) = child.named_child(0)
            && is_fixture_decorator(parsed, expression, bindings)
        {
            return true;
        }
    }
    false
}

fn is_fixture_decorator(parsed: &ParsedFile, expression: Node<'_>, bindings: &FxHashMap<String, String>) -> bool {
    let raw = match expression.kind() == "call" {
        true => fast_callee(parsed, expression).into_owned(),
        false => parsed.node_text(expression).to_string(),
    };
    let qualified = qualified_callee(&raw, bindings);
    let resolved = qualified.as_deref().unwrap_or(&raw);
    FIXTURES.contains(&resolved) || raw.rsplit('.').next() == Some("fixture")
}
