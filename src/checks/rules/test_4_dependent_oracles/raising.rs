use super::assertions::{normalized, tautology_reason};
use super::to_finding;
use crate::checks::definitions::FileVisitor;
use crate::checks::testing::suite_a::script_scopes::nodes_in_spans;
use crate::reports::findings::Finding;
use crate::syntax::calls::callee_of;
use crate::syntax::fields::{child_by_field_id, field_ids};
use crate::syntax::parsing::subtree_nodes;
use crate::syntax::python_calls::{import_bindings, qualified_callee};
use crate::syntax::python_scopes::ancestors;
use crate::syntax::python_tests::{is_python_test_module, is_test_definition};
use crate::syntax::{Language, ParsedFile, kind_id_for, kind_name, named_children};
use std::collections::HashMap;
use std::num::NonZeroU16;
use std::sync::LazyLock;
use tree_sitter::Node;
const RAISING_METHODS: &[&str] = &["self.assertRaises", "self.assertRaisesRegex"];
const TEST_CASE_CLASSES: &[&str] = &["unittest.TestCase", "unittest.IsolatedAsyncioTestCase"];
const MAX_SUPERCLASS_DEPTH: usize = 32;
fn kind(node: Node<'_>) -> &'static str {
    kind_name(Language::Python, node.kind_id())
}
fn superclasses_field_id() -> Option<NonZeroU16> {
    static ID: LazyLock<Option<NonZeroU16>> =
        LazyLock::new(|| Language::Python.ts_language().field_id_for_name("superclasses"));
    *ID
}
pub(super) struct RaisingContexts<'a> {
    bindings: HashMap<String, String>,
    classes: HashMap<String, Node<'a>>,
}
impl<'a> RaisingContexts<'a> {
    fn new(parsed: &'a ParsedFile, class_nodes: &[Node<'a>]) -> Self {
        let name_field = field_ids(Language::Python).name;
        let classes = class_nodes
            .iter()
            .filter_map(|&node| {
                child_by_field_id(node, name_field).map(|name| (parsed.node_text(name).to_string(), node))
            })
            .collect();
        Self {
            bindings: import_bindings(parsed),
            classes,
        }
    }
    fn is_test_case(&self, parsed: &ParsedFile, definition: Node<'_>, depth: usize) -> bool {
        if depth > MAX_SUPERCLASS_DEPTH {
            return false;
        }
        let Some(superclasses) = child_by_field_id(definition, superclasses_field_id()) else {
            return false;
        };
        named_children(superclasses).into_iter().any(|base| {
            let name = normalized(parsed, base);
            if let Some(qualified) = qualified_callee(&name, &self.bindings)
                && TEST_CASE_CLASSES.contains(&qualified.as_str())
            {
                return true;
            }
            match self.classes.get(&name) {
                Some(local) if local.id() != definition.id() => self.is_test_case(parsed, *local, depth + 1),
                _ => false,
            }
        })
    }
    fn raises(&self, parsed: &ParsedFile, call: Node<'_>) -> bool {
        let callee = callee_of(&parsed.text, call);
        if qualified_callee(&callee, &self.bindings).as_deref() == Some("pytest.raises") {
            return true;
        }
        if !RAISING_METHODS.contains(&callee.as_ref()) {
            return false;
        }
        ancestors(call)
            .into_iter()
            .find(|holder| kind(*holder) == "class_definition")
            .is_some_and(|definition| self.is_test_case(parsed, definition, 0))
    }
    fn opens(&self, parsed: &ParsedFile, statement: Node<'_>) -> bool {
        let value_field = field_ids(Language::Python).value;
        let Some(first) = named_children(statement).first().copied() else {
            return false;
        };
        subtree_nodes(first).into_iter().any(|item| {
            kind(item) == "with_item"
                && child_by_field_id(item, value_field)
                    .filter(|value| kind(*value) == "call")
                    .is_some_and(|value| self.raises(parsed, value))
        })
    }
    fn encloses(&self, parsed: &ParsedFile, node: Node<'_>) -> bool {
        for holder in ancestors(node) {
            if is_test_definition(&parsed.text, holder) {
                return false;
            }
            if kind(holder) == "with_statement" && self.opens(parsed, holder) {
                return true;
            }
        }
        false
    }
}
pub(super) fn dependent_assertions<'a>(
    parsed: &'a ParsedFile,
    tests: &[Node<'a>],
    classes: &[Node<'a>],
    candidates: &[Node<'a>],
) -> Vec<(Node<'a>, String)> {
    let mut contexts: Option<RaisingContexts<'_>> = None;
    let mut found = Vec::new();
    for node in nodes_in_spans(candidates, tests) {
        let Some(reason) = tautology_reason(parsed, node) else {
            continue;
        };
        let contexts = contexts.get_or_insert_with(|| RaisingContexts::new(parsed, classes));
        if !contexts.encloses(parsed, node) {
            found.push((node, reason));
        }
    }
    found
}
struct PythonTautologyVisitor<'a> {
    fn_id: u16,
    class_id: u16,
    assert_id: u16,
    call_id: u16,
    check_calls: bool,
    tests: Vec<Node<'a>>,
    classes: Vec<Node<'a>>,
    candidates: Vec<Node<'a>>,
}
impl<'a> FileVisitor<'a> for PythonTautologyVisitor<'a> {
    fn visit(&mut self, parsed: &'a ParsedFile, node: Node<'a>) {
        let id = node.kind_id();
        if id == self.assert_id || (self.check_calls && id == self.call_id) {
            self.candidates.push(node);
        } else if id == self.fn_id && is_test_definition(&parsed.text, node) {
            self.tests.push(node);
        } else if id == self.class_id {
            self.classes.push(node);
        }
    }
    fn finish(self: Box<Self>, parsed: &'a ParsedFile, out: &mut Vec<Finding>) {
        if !is_python_test_module(parsed) || self.tests.is_empty() || self.candidates.is_empty() {
            return;
        }
        let items = dependent_assertions(parsed, &self.tests, &self.classes, &self.candidates);
        out.extend(
            items
                .into_iter()
                .map(|(node, problem)| to_finding(parsed, node, problem)),
        );
    }
}
pub(super) fn start_python<'a>(parsed: &'a ParsedFile) -> Box<dyn FileVisitor<'a> + 'a> {
    let lang = Language::Python;
    Box::new(PythonTautologyVisitor {
        fn_id: kind_id_for(lang, "function_definition"),
        class_id: kind_id_for(lang, "class_definition"),
        assert_id: kind_id_for(lang, "assert_statement"),
        call_id: kind_id_for(lang, "call"),
        check_calls: parsed.text.contains("assertEqual") || parsed.text.contains("assertIs"),
        tests: Vec::new(),
        classes: Vec::new(),
        candidates: Vec::new(),
    })
}
