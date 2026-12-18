use super::assertions::{normalized, tautology_reason};
use crate::checks::testing::suite_a::script_scopes::nodes_in_spans;
use crate::syntax::calls::callee_of;
use crate::syntax::parsing::subtree_nodes;
use crate::syntax::python_calls::{import_bindings, qualified_callee};
use crate::syntax::python_scopes::ancestors;
use crate::syntax::python_tests::is_test_definition;
use crate::syntax::{ParsedFile, named_children};
use std::collections::HashMap;
use tree_sitter::Node;
const RAISING_METHODS: &[&str] = &["self.assertRaises", "self.assertRaisesRegex"];
const TEST_CASE_CLASSES: &[&str] = &["unittest.TestCase", "unittest.IsolatedAsyncioTestCase"];
const MAX_SUPERCLASS_DEPTH: usize = 32;
pub(super) struct RaisingContexts<'a> {
    bindings: HashMap<String, String>,
    classes: HashMap<String, Node<'a>>,
}
impl<'a> RaisingContexts<'a> {
    fn new(parsed: &'a ParsedFile) -> Self {
        let classes = parsed
            .nodes_of(&["class_definition"])
            .into_iter()
            .filter_map(|node| {
                node.child_by_field_name("name")
                    .map(|name| (parsed.node_text(name).to_string(), node))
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
        let Some(superclasses) = definition.child_by_field_name("superclasses") else {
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
            .find(|holder| holder.kind() == "class_definition")
            .is_some_and(|definition| self.is_test_case(parsed, definition, 0))
    }
    fn opens(&self, parsed: &ParsedFile, statement: Node<'_>) -> bool {
        let Some(first) = named_children(statement).first().copied() else {
            return false;
        };
        subtree_nodes(first).into_iter().any(|item| {
            item.kind() == "with_item"
                && item
                    .child_by_field_name("value")
                    .filter(|value| value.kind() == "call")
                    .is_some_and(|value| self.raises(parsed, value))
        })
    }
    fn encloses(&self, parsed: &ParsedFile, node: Node<'_>) -> bool {
        for holder in ancestors(node) {
            if is_test_definition(&parsed.text, holder) {
                return false;
            }
            if holder.kind() == "with_statement" && self.opens(parsed, holder) {
                return true;
            }
        }
        false
    }
}
pub(super) fn dependent_assertions(parsed: &ParsedFile) -> Vec<(Node<'_>, String)> {
    if !parsed.text.contains("assert") {
        return Vec::new();
    }
    let tests: Vec<Node<'_>> = parsed
        .nodes_of(&["function_definition"])
        .into_iter()
        .filter(|node| is_test_definition(&parsed.text, *node))
        .collect();
    if tests.is_empty() {
        return Vec::new();
    }
    let mut contexts: Option<RaisingContexts<'_>> = None;
    let mut found = Vec::new();
    let candidates = if parsed.text.contains("assertEqual") || parsed.text.contains("assertIs") {
        parsed.nodes_of(&["assert_statement", "call"])
    } else {
        parsed.nodes_of(&["assert_statement"])
    };
    for node in nodes_in_spans(&candidates, &tests) {
        let Some(reason) = tautology_reason(parsed, node) else {
            continue;
        };
        let contexts = contexts.get_or_insert_with(|| RaisingContexts::new(parsed));
        if !contexts.encloses(parsed, node) {
            found.push((node, reason));
        }
    }
    found
}
