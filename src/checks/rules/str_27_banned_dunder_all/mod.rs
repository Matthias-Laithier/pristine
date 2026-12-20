#[cfg(test)]
mod tests;

use crate::checks::core::readability_python::contract::{children, finding, unwrap_expression};
use crate::checks::definitions::{CheckLanguages, FileCheck, FindingScope};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{Language, ParsedFile};
use tree_sitter::Node;
const DUNDER_ALL: &str = "__all__";
const DUNDER_MESSAGE: &str =
    "Python __all__ is banned; import directly from the owning module and use a leading underscore for private names";
const CONTAINERS: &[&str] = &[
    "pattern_list",
    "tuple_pattern",
    "list_pattern",
    "list_splat_pattern",
    "parenthesized_expression",
];
const NAMESPACE_CALLS: &[&str] = &["globals", "locals", "vars"];
const ATTR_MUTATION_CALLS: &[&str] = &["setattr", "delattr"];
const LIST_METHODS: &[&str] = &[
    "append", "extend", "insert", "remove", "pop", "clear", "sort", "reverse",
];
pub const CHECK: FileCheck = FileCheck {
    check_id: "STR-27",
    anchor: FindingScope::Line,
    title: "Banned Python __all__",
    summary: concat!(
        "Python __all__ definitions, mutations, deletions, and imports. ",
        "Import directly from the owning module and use a leading underscore for private names."
    ),
    languages: CheckLanguages::PythonOnly,
    run: check_banned_dunder_all,
};
#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = None;
fn is_dunder_all_string(parsed: &ParsedFile, node: Option<Node<'_>>) -> bool {
    let Some(node) = node.filter(|node| node.kind() == "string" && node.child_count() == 3) else {
        return false;
    };
    node.child(1)
        .is_some_and(|content| parsed.node_text(content) == DUNDER_ALL)
}
fn is_namespace_dict(parsed: &ParsedFile, node: Option<Node<'_>>) -> bool {
    let Some(node) = node else {
        return false;
    };
    if node.kind() == "call" {
        return node.child_by_field_name("function").is_some_and(|function| {
            function.kind() == "identifier" && NAMESPACE_CALLS.contains(&parsed.node_text(function))
        });
    }
    node.kind() == "attribute"
        && node
            .child_by_field_name("attribute")
            .is_some_and(|attribute| parsed.node_text(attribute) == "__dict__")
}
fn writes_dunder_all(parsed: &ParsedFile, target: Option<Node<'_>>) -> bool {
    let Some(target) = target else {
        return false;
    };
    match target.kind() {
        "identifier" => parsed.node_text(target) == DUNDER_ALL,
        "attribute" => target
            .child_by_field_name("attribute")
            .is_some_and(|attribute| parsed.node_text(attribute) == DUNDER_ALL),
        "subscript" => {
            let value = target.child_by_field_name("value");
            writes_dunder_all(parsed, value)
                || (is_namespace_dict(parsed, value)
                    && is_dunder_all_string(parsed, target.child_by_field_name("subscript")))
        }
        kind if CONTAINERS.contains(&kind) => children(target)
            .into_iter()
            .any(|child| writes_dunder_all(parsed, Some(child))),
        _ => false,
    }
}
fn positional_args<'a>(call: Node<'a>) -> Vec<Node<'a>> {
    call.child_by_field_name("arguments")
        .map_or_else(Vec::new, |arguments| {
            children(arguments)
                .into_iter()
                .filter(|argument| argument.kind() != "keyword_argument")
                .collect()
        })
}
fn attribute_mutation_call(parsed: &ParsedFile, call: Node<'_>, function: Node<'_>) -> bool {
    let object = function.child_by_field_name("object");
    let attribute = function
        .child_by_field_name("attribute")
        .map_or("", |node| parsed.node_text(node));
    if LIST_METHODS.contains(&attribute) && writes_dunder_all(parsed, object) {
        return true;
    }
    attribute == "setdefault"
        && is_namespace_dict(parsed, object)
        && positional_args(call)
            .first()
            .is_some_and(|argument| is_dunder_all_string(parsed, Some(*argument)))
}
fn is_dunder_all_mutation_call(parsed: &ParsedFile, call: Node<'_>) -> bool {
    let Some(function) = call.child_by_field_name("function") else {
        return false;
    };
    if function.kind() == "attribute" {
        return attribute_mutation_call(parsed, call, function);
    }
    function.kind() == "identifier"
        && ATTR_MUTATION_CALLS.contains(&parsed.node_text(function))
        && positional_args(call)
            .get(1)
            .is_some_and(|argument| is_dunder_all_string(parsed, Some(*argument)))
}
fn binds_dunder_all_import(parsed: &ParsedFile, statement: Node<'_>) -> bool {
    parsed
        .child_nodes_by_field(statement, "name")
        .into_iter()
        .any(|import| {
            let bound = import
                .child_by_field_name("alias")
                .filter(|_| import.kind() == "aliased_import")
                .unwrap_or(import);
            parsed.node_text(bound) == DUNDER_ALL
        })
}
fn write_nodes<'a>(parsed: &'a ParsedFile) -> Vec<Node<'a>> {
    let assignments = parsed
        .nodes_of(&["assignment", "augmented_assignment"])
        .into_iter()
        .filter(|node| writes_dunder_all(parsed, node.child_by_field_name("left")));
    let named = parsed.nodes_of(&["named_expression"]).into_iter().filter(|node| {
        node.child_by_field_name("name")
            .is_some_and(|name| parsed.node_text(name) == DUNDER_ALL)
    });
    let deletions = parsed.nodes_of(&["delete_statement"]).into_iter().filter(|node| {
        children(*node)
            .into_iter()
            .any(|child| writes_dunder_all(parsed, Some(unwrap_expression(child))))
    });
    assignments.chain(named).chain(deletions).collect()
}
fn call_nodes<'a>(parsed: &'a ParsedFile) -> Vec<Node<'a>> {
    let imports = parsed
        .nodes_of(&["import_from_statement"])
        .into_iter()
        .filter(|node| binds_dunder_all_import(parsed, *node));
    let calls = parsed
        .nodes_of(&["call"])
        .into_iter()
        .filter(|node| is_dunder_all_mutation_call(parsed, *node));
    imports.chain(calls).collect()
}
fn matched_nodes<'a>(parsed: &'a ParsedFile) -> Vec<Node<'a>> {
    let mut matches = write_nodes(parsed);
    matches.extend(call_nodes(parsed));
    matches.sort_by_key(|node| (node.start_byte(), node.end_byte()));
    matches
}
fn check_banned_dunder_all(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.language != Language::Python || !parsed.text.contains(DUNDER_ALL) {
        return Vec::new();
    }
    matched_nodes(parsed)
        .into_iter()
        .map(|node| finding(parsed, node, "STR-27", Severity::Error, DUNDER_MESSAGE))
        .collect()
}
