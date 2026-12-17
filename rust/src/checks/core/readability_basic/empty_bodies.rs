use tree_sitter::Node;

use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::is_docstring;
use crate::syntax::{Language, ParsedFile, line_of, named_children};

pub const CHECK_ID: &str = "STR-21";
const PYTHON_LANGUAGE: Language = Language::Python;
const DEFINITION_KINDS: &[&str] = &["class_definition", "function_definition"];

fn is_docstring_statement(statement: Node<'_>) -> bool {
    let candidate = if statement.kind() == "expression_statement" && statement.named_child_count() == 1 {
        match statement.named_child(0) {
            Some(inner) => inner,
            None => return false,
        }
    } else {
        statement
    };
    is_docstring(candidate)
}

fn is_empty(node: Node<'_>) -> bool {
    let Some(body) = node.child_by_field_name("body") else {
        return true;
    };
    let statements: Vec<Node<'_>> = named_children(body)
        .into_iter()
        .filter(|child| child.kind() != "comment")
        .collect();
    statements.is_empty() || statements.iter().all(|statement| is_docstring_statement(*statement))
}

fn check_empty_bodies(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.language != PYTHON_LANGUAGE {
        return Vec::new();
    }
    let mut findings = Vec::new();
    for node in parsed.nodes_of(DEFINITION_KINDS) {
        if !is_empty(node) {
            continue;
        }
        let name = node
            .child_by_field_name("name")
            .map(|name| parsed.node_text(name))
            .filter(|name| !name.is_empty())
            .unwrap_or("<anonymous>");
        let kind = if node.kind() == "class_definition" {
            "class"
        } else {
            "function"
        };
        findings.push(Finding::code(
            &parsed.path,
            line_of(node),
            CHECK_ID,
            Severity::Error,
            format!("{kind} '{name}' has an empty body; implement the body or remove the unused definition"),
        ));
    }
    findings
}

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "No Empty Class or Function Bodies",
    summary: "Python classes and functions whose body contains only docstrings; add pass, ..., or real code. A pass \
              or ... marks an intentional empty body.",
    languages: CheckLanguages::PythonOnly,
    run: check_empty_bodies,
};
