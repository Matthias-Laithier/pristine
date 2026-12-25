use std::collections::HashMap;
use std::path::Path;

use tree_sitter::Node;

use super::marks::{SKIP_FIX, error, is_fixture, is_python_const_bool, is_skip_call, mark_error, mark_skip_name};
use crate::checks::definitions::FileVisitor;
use crate::reports::findings::Finding;
use crate::syntax::ParsedFile;
use crate::syntax::calls::callee_of;
use crate::syntax::named_children;
use crate::syntax::parsing::subtree_nodes;
use crate::syntax::python_tests::{PYTEST_CONFTEST, is_test_definition};

pub(super) const PYTHON_KINDS: &[&str] = &["decorator", "assignment", "function_definition", "class_definition"];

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

struct PythonSkippedVisitor<'a> {
    is_conftest: bool,
    defines_tests: bool,
    has_decorators: bool,
    has_pytestmark: bool,
    decorators: Vec<Node<'a>>,
    pytestmarks: Vec<Node<'a>>,
    functions: Vec<Node<'a>>,
}

fn visit_pytestmark_assignment(
    parsed: &ParsedFile,
    assignment: Node<'_>,
    bindings: &HashMap<String, String>,
    out: &mut Vec<Finding>,
) {
    let Some(right) = assignment.child_by_field_name("right") else {
        return;
    };
    for node in subtree_nodes(right) {
        if let Some(name) = mark_skip_name(parsed, node, bindings) {
            out.push(mark_error(parsed, node, &name, true));
        }
    }
}

impl<'a> PythonSkippedVisitor<'a> {
    fn visit_function(&mut self, parsed: &'a ParsedFile, node: Node<'a>) {
        let is_test = is_test_definition(&parsed.text, node);
        self.defines_tests |= is_test;
        let decorated = node
            .parent()
            .is_some_and(|parent| parent.kind() == "decorated_definition");
        if is_test || decorated {
            self.functions.push(node);
        }
    }
}

impl<'a> FileVisitor<'a> for PythonSkippedVisitor<'a> {
    fn visit(&mut self, parsed: &'a ParsedFile, node: Node<'a>) {
        match node.kind() {
            "decorator" if self.has_decorators => self.decorators.push(node),
            "assignment"
                if self.has_pytestmark && parsed.text_of(node.child_by_field_name("left")) == Some("pytestmark") =>
            {
                self.pytestmarks.push(node);
            }
            "function_definition" => self.visit_function(parsed, node),
            "class_definition" if !self.defines_tests && is_test_definition(&parsed.text, node) => {
                self.defines_tests = true;
            }
            _ => {}
        }
    }

    fn finish(self: Box<Self>, parsed: &'a ParsedFile, out: &mut Vec<Finding>) {
        if (!self.is_conftest && !self.defines_tests)
            || (self.decorators.is_empty() && self.pytestmarks.is_empty() && self.functions.is_empty())
        {
            return;
        }
        let bindings = parsed.import_bindings_ref();
        out.extend(
            self.decorators
                .into_iter()
                .filter_map(|decorator| decorator_finding(parsed, decorator, bindings)),
        );
        for assignment in self.pytestmarks {
            visit_pytestmark_assignment(parsed, assignment, bindings, out);
        }
        for function in self.functions {
            if is_test_definition(&parsed.text, function) || is_fixture_function(parsed, function, bindings) {
                function_skip_findings(parsed, function, bindings, out);
            }
        }
    }
}

pub(super) fn start_python<'a>(parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    let is_conftest = Path::new(&parsed.path).file_name().and_then(|name| name.to_str()) == Some(PYTEST_CONFTEST);
    Some(Box::new(PythonSkippedVisitor {
        is_conftest,
        defines_tests: false,
        has_decorators: parsed.text.contains('@'),
        has_pytestmark: parsed.text.contains("pytestmark"),
        decorators: Vec::new(),
        pytestmarks: Vec::new(),
        functions: Vec::new(),
    }))
}
