mod python;
#[cfg(test)]
mod tests;

use std::collections::HashSet;

use tree_sitter::Node;

use crate::checks::composition::oop_and_imports::class_syntax::{
    ALL_SCRIPT_CLASSES, STATELESS_CHECK_ID as CHECK_ID, STATELESS_MESSAGE as MESSAGE, base_name, body_children,
    children, module_classes, plain_header,
};
use crate::checks::definitions::{CheckLanguages, FileCheck, FindingScope};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::{subtree_nodes, typed_subtree_nodes};
use crate::syntax::{Language, ParsedFile, line_of, named_children};
use python::findings as python_findings;

const WRITE_KINDS: &[&str] = &[
    "assignment_expression",
    "augmented_assignment_expression",
    "update_expression",
    "unary_expression",
];

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    anchor: FindingScope::Line,
    title: "Stateless Classes",
    summary: concat!(
        "Python module-level classes that only group static or class methods, with one public method or private helpers, no bases, decorators, attributes, or instances. ",
        "JS/TS: plain classes with one public static operation and optional private helpers, no state, this/super use, inheritance, decorators, or non-namespace references in their module."
    ),
    languages: CheckLanguages::PythonAndScript,
    run: check_stateless_classes,
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = None;

fn static_method(node: Node<'_>) -> bool {
    let members = children(node);
    node.kind() == "method_definition"
        && members.iter().any(|child| child.kind() == "static")
        && !members
            .iter()
            .any(|child| matches!(child.kind(), "decorator" | "get" | "set"))
        && node
            .child_by_field_name("name")
            .is_some_and(|name| matches!(name.kind(), "property_identifier" | "private_property_identifier"))
        && !body_children(node).is_empty()
        && !subtree_nodes(node)
            .iter()
            .any(|child| matches!(child.kind(), "this" | "super"))
}

fn is_public(parsed: &ParsedFile, method: Node<'_>) -> bool {
    let name = parsed.text_of(method.child_by_field_name("name")).unwrap_or("");
    !name.starts_with(['_', '#'])
        && !named_children(method)
            .iter()
            .any(|child| matches!(parsed.node_text(*child), "private" | "protected"))
}

fn namespace_use(found: Node<'_>) -> bool {
    let Some(parent) = found
        .parent()
        .filter(|parent| parent.child_by_field_name("object") == Some(found))
    else {
        return false;
    };
    parent.kind() == "member_expression"
        && parent
            .parent()
            .is_none_or(|grandparent| !WRITE_KINDS.contains(&grandparent.kind()))
}

fn namespace_only(parsed: &ParsedFile, node: Node<'_>, name: &str) -> bool {
    let declaration = node.child_by_field_name("name");
    !typed_subtree_nodes(parsed.root(), &["string"])
        .iter()
        .any(|found| parsed.node_text(*found).contains(name))
        && typed_subtree_nodes(parsed.root(), &["identifier", "type_identifier"])
            .iter()
            .filter(|found| Some(**found) != declaration && parsed.node_text(**found) == name)
            .all(|found| namespace_use(*found))
}

fn candidate_classes<'a>(parsed: &'a ParsedFile) -> Vec<(&'a str, Node<'a>)> {
    let classes = module_classes(parsed, &["class_declaration", "abstract_class_declaration"]);
    let mut candidates: Vec<_> = classes
        .iter()
        .filter(|(_, node)| {
            let methods = body_children(**node);
            plain_header(**node)
                && !methods.is_empty()
                && methods.iter().all(|method| static_method(*method))
                && methods.iter().filter(|method| is_public(parsed, **method)).count() == 1
        })
        .map(|(name, node)| (*name, *node))
        .collect();
    candidates.sort_by_key(|(_, node)| node.start_byte());
    candidates
}

fn script_findings(parsed: &ParsedFile) -> Vec<Finding> {
    if !parsed.text.contains("class") || !parsed.text.contains("static") {
        return Vec::new();
    }
    let candidates = candidate_classes(parsed);
    if candidates.is_empty() {
        return Vec::new();
    }
    let extended: HashSet<&str> = typed_subtree_nodes(parsed.root(), ALL_SCRIPT_CLASSES)
        .into_iter()
        .filter_map(|node| base_name(parsed, node))
        .collect();
    candidates
        .into_iter()
        .filter(|(name, node)| !extended.contains(name) && namespace_only(parsed, *node, name))
        .map(|(name, node)| {
            Finding::code(
                parsed.path.clone(),
                line_of(node),
                CHECK_ID,
                Severity::Warning,
                MESSAGE.replace("{name}", name),
            )
        })
        .collect()
}

pub fn check_stateless_classes(parsed: &ParsedFile) -> Vec<Finding> {
    match parsed.language {
        Language::Python => python_findings(parsed),
        language if language.is_script() && !parsed.is_test => script_findings(parsed),
        _ => Vec::new(),
    }
}
