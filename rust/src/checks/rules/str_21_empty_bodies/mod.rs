mod rust;
#[cfg(test)]
mod rust_tests;
#[cfg(test)]
mod tests;

use tree_sitter::Node;

use crate::checks::definitions::{CheckLanguages, FileCheck, FindingScope, NodeVisitor, VisitorFileCheck};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::is_docstring;
use crate::syntax::{Language, ParsedFile, line_of};

pub const CHECK: VisitorFileCheck = VisitorFileCheck {
    check: FileCheck {
        anchor: FindingScope::Line,
        check_id: "STR-21",
        title: "No Empty Class or Function Bodies",
        summary: concat!(
            "Python classes and functions whose body contains only docstrings (pass or ... marks an intentional empty body), ",
            "and Rust production functions with empty `{}` bodies outside trait definitions/implementations, intentional ",
            "no-op hooks, `#[cfg]` shims, and test scopes."
        ),
        languages: CheckLanguages::PythonAndRust,
        run: check_empty_bodies,
    },
    visitor: NodeVisitor::Stateless {
        kinds: visitor_kinds,
        prefilter: visitor_prefilter,
        visit: visit_node,
    },
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::production("src/empty.rs", "fn empty_step() {}\n"));

const DEFINITION_KINDS: &[&str] = &["class_definition", "function_definition"];
const RUST_FUNCTION_KINDS: &[&str] = &["function_item"];

fn visitor_kinds(language: Language) -> &'static [&'static str] {
    match language {
        Language::Python => DEFINITION_KINDS,
        Language::Rust => RUST_FUNCTION_KINDS,
        _ => &[],
    }
}

fn visitor_prefilter(parsed: &ParsedFile) -> bool {
    match parsed.language {
        Language::Python => true,
        Language::Rust => rust::applies(parsed),
        _ => false,
    }
}

fn visit_node(parsed: &ParsedFile, node: Node<'_>, out: &mut Vec<Finding>) {
    if parsed.language.is_rust() {
        if let Some(hit) = rust::empty_body_finding(parsed, node) {
            out.push(hit);
        }
    } else if is_empty_body(node) {
        out.push(empty_body_finding(parsed, node));
    }
}

fn is_docstring_statement(statement: Node<'_>) -> bool {
    if statement.kind() != "expression_statement" {
        return is_docstring(statement);
    }
    statement.named_child(0).is_some_and(is_docstring)
}

fn is_empty_body(node: Node<'_>) -> bool {
    let Some(body) = node.child_by_field_name("body") else {
        return true;
    };
    let mut cursor = body.walk();
    body.named_children(&mut cursor)
        .filter(|child| child.kind() != "comment")
        .all(is_docstring_statement)
}

fn empty_body_finding(parsed: &ParsedFile, node: Node<'_>) -> Finding {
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
    let message = format!("{kind} '{name}' has an empty body; implement the body or remove the unused definition");
    Finding::code(&parsed.path, line_of(node), "STR-21", Severity::Error, message)
}

fn check_empty_bodies(parsed: &ParsedFile) -> Vec<Finding> {
    CHECK.visitor.run(parsed)
}
