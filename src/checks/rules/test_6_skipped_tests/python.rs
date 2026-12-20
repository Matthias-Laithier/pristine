use std::collections::HashMap;

use tree_sitter::Node;

use super::marks::{SKIP_FIX, error, is_fixture, is_python_const_bool, is_skip_call, mark_error, mark_skip_name};
use crate::checks::definitions::FileVisitor;
use crate::reports::findings::Finding;
use crate::syntax::ParsedFile;
use crate::syntax::calls::callee_of;
use crate::syntax::named_children;
use crate::syntax::parsing::subtree_nodes;
use crate::syntax::python_calls::import_bindings_in;
use crate::syntax::python_tests::{is_python_test_module, is_test_definition};

pub(super) const PYTHON_KINDS: &[&str] = &["decorator", "assignment", "function_definition"];

fn skip_call_in_statement<'tree>(
    parsed: &ParsedFile,
    statement: Node<'tree>,
    bindings: &HashMap<String, String>,
) -> Option<(Node<'tree>, String)> {
    let target = statement
        .named_child(0)
        .filter(|_| statement.kind() == "expression_statement")
        .unwrap_or(statement);
    if target.kind() != "call" {
        return None;
    }
    let callee = callee_of(&parsed.text, target);
    is_skip_call(&callee, bindings).then(|| (target, callee.into_owned()))
}

fn constant_if_skips<'tree>(
    parsed: &ParsedFile,
    statement: Node<'tree>,
    bindings: &HashMap<String, String>,
) -> Vec<(Node<'tree>, String)> {
    let constant = statement.kind() == "if_statement"
        && is_python_const_bool(parsed, statement.child_by_field_name("condition"), true);
    let Some(consequence) = statement.child_by_field_name("consequence").filter(|_| constant) else {
        return Vec::new();
    };
    named_children(consequence)
        .into_iter()
        .filter_map(|statement| skip_call_in_statement(parsed, statement, bindings))
        .collect()
}

fn function_skip_findings(
    parsed: &ParsedFile,
    function: Node<'_>,
    bindings: &HashMap<String, String>,
    findings: &mut Vec<Finding>,
) {
    let Some(body) = function.child_by_field_name("body") else {
        return;
    };
    for statement in named_children(body) {
        if let Some((target, callee)) = skip_call_in_statement(parsed, statement, bindings) {
            findings.push(error(parsed, target, format!("unconditional '{callee}()'; {SKIP_FIX}")));
            continue;
        }
        for (target, callee) in constant_if_skips(parsed, statement, bindings) {
            findings.push(error(parsed, target, format!("unconditional '{callee}()'; {SKIP_FIX}")));
        }
    }
}

fn decorator_finding(parsed: &ParsedFile, decorator: Node<'_>, bindings: &HashMap<String, String>) -> Option<Finding> {
    let expression = decorator.named_child(0).filter(|_| decorator.named_child_count() > 0)?;
    let name = mark_skip_name(parsed, expression, bindings)?;
    Some(mark_error(parsed, decorator, &name, false))
}

fn is_fixture_function(parsed: &ParsedFile, function: Node<'_>, bindings: &HashMap<String, String>) -> bool {
    function.parent().is_some_and(|parent| {
        parent.kind() == "decorated_definition"
            && named_children(parent)
                .into_iter()
                .any(|child| is_fixture(parsed, child, bindings))
    })
}

struct PythonSkippedVisitor {
    bindings: HashMap<String, String>,
    has_decorators: bool,
    has_pytestmark: bool,
    decorator_findings: Vec<Finding>,
    pytestmark_findings: Vec<Finding>,
    body_findings: Vec<Finding>,
}

impl PythonSkippedVisitor {
    fn visit_pytestmark(&mut self, parsed: &ParsedFile, assignment: Node<'_>) {
        if parsed.text_of(assignment.child_by_field_name("left")) != Some("pytestmark") {
            return;
        }
        let Some(right) = assignment.child_by_field_name("right") else {
            return;
        };
        for node in subtree_nodes(right) {
            if let Some(name) = mark_skip_name(parsed, node, &self.bindings) {
                self.pytestmark_findings.push(mark_error(parsed, node, &name, true));
            }
        }
    }
}

impl<'a> FileVisitor<'a> for PythonSkippedVisitor {
    fn visit(&mut self, parsed: &'a ParsedFile, node: Node<'a>) {
        match node.kind() {
            "decorator" if self.has_decorators => {
                if let Some(found) = decorator_finding(parsed, node, &self.bindings) {
                    self.decorator_findings.push(found);
                }
            }
            "assignment" if self.has_pytestmark => self.visit_pytestmark(parsed, node),
            "function_definition"
                if is_test_definition(&parsed.text, node) || is_fixture_function(parsed, node, &self.bindings) =>
            {
                function_skip_findings(parsed, node, &self.bindings, &mut self.body_findings);
            }
            _ => {}
        }
    }

    fn finish(self: Box<Self>, _parsed: &'a ParsedFile, out: &mut Vec<Finding>) {
        out.extend(self.decorator_findings);
        out.extend(self.pytestmark_findings);
        out.extend(self.body_findings);
    }
}

pub(super) fn start_python<'a>(parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    if !is_python_test_module(parsed) {
        return None;
    }
    Some(Box::new(PythonSkippedVisitor {
        bindings: import_bindings_in(&parsed.text, parsed.root()),
        has_decorators: parsed.text.contains('@'),
        has_pytestmark: parsed.text.contains("pytestmark"),
        decorator_findings: Vec::new(),
        pytestmark_findings: Vec::new(),
        body_findings: Vec::new(),
    }))
}
