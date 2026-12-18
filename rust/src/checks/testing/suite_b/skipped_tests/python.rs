use std::collections::HashMap;

use tree_sitter::Node;

use super::marks::{SKIP_FIX, error, is_fixture, is_python_const_bool, is_skip_call, mark_error, mark_skip_name};
use crate::reports::findings::Finding;
use crate::syntax::ParsedFile;
use crate::syntax::calls::callee_of;
use crate::syntax::named_children;
use crate::syntax::parsing::subtree_nodes;
use crate::syntax::python_calls::import_bindings;
use crate::syntax::python_tests::{is_python_test_module, is_test_definition};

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

fn decorator_findings(parsed: &ParsedFile, bindings: &HashMap<String, String>) -> Vec<Finding> {
    if !parsed.text.contains('@') {
        return Vec::new();
    }
    parsed
        .nodes_of(&["decorator"])
        .into_iter()
        .filter_map(|decorator| decorator_finding(parsed, decorator, bindings))
        .collect()
}

fn pytestmark_nodes(parsed: &ParsedFile) -> Vec<Node<'_>> {
    if !parsed.text.contains("pytestmark") {
        return Vec::new();
    }
    parsed
        .nodes_of(&["assignment"])
        .into_iter()
        .filter(|assignment| parsed.text_of(assignment.child_by_field_name("left")) == Some("pytestmark"))
        .filter_map(|assignment| assignment.child_by_field_name("right"))
        .flat_map(subtree_nodes)
        .collect()
}

fn pytestmark_findings(parsed: &ParsedFile, bindings: &HashMap<String, String>) -> Vec<Finding> {
    pytestmark_nodes(parsed)
        .into_iter()
        .filter_map(|node| {
            let name = mark_skip_name(parsed, node, bindings)?;
            Some(mark_error(parsed, node, &name, true))
        })
        .collect()
}

fn is_fixture_function(parsed: &ParsedFile, function: Node<'_>, bindings: &HashMap<String, String>) -> bool {
    function.parent().is_some_and(|parent| {
        parent.kind() == "decorated_definition"
            && named_children(parent)
                .into_iter()
                .any(|child| is_fixture(parsed, child, bindings))
    })
}

fn body_findings(parsed: &ParsedFile, bindings: &HashMap<String, String>, findings: &mut Vec<Finding>) {
    for function in parsed.nodes_of(&["function_definition"]) {
        let fixture = is_fixture_function(parsed, function, bindings);
        if is_test_definition(&parsed.text, function) || fixture {
            function_skip_findings(parsed, function, bindings, findings);
        }
    }
}

pub(super) fn skipped(parsed: &ParsedFile) -> Vec<Finding> {
    if !is_python_test_module(parsed) {
        return Vec::new();
    }
    let bindings = import_bindings(parsed);
    let mut findings = decorator_findings(parsed, &bindings);
    findings.extend(pytestmark_findings(parsed, &bindings));
    body_findings(parsed, &bindings, &mut findings);
    findings
}
