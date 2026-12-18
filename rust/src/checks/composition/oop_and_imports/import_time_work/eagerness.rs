use tree_sitter::Node;

use super::patterns::MAIN_GUARD;
use crate::syntax::{ParsedFile, children_by_field, named_children};

const SCRIPT_DEFERRED_KINDS: &[&str] = &[
    "arrow_function",
    "function_declaration",
    "function_expression",
    "generator_function_declaration",
];
const PYTHON_STOP_TEXT: &str = "import_statement import_from_statement typed_parameter comment";
const SCRIPT_STOP_TEXT: &str = "function_definition function_declaration generator_function_declaration lambda arrow_function function_expression decorator generator_function import_statement comment interface_declaration type_alias_declaration";

fn is_js_field(kind: &str) -> bool {
    matches!(kind, "public_field_definition" | "field_definition")
}

fn allows_script(parent: Node<'_>, child: Node<'_>) -> bool {
    let kind = parent.kind();
    if matches!(kind, "class_declaration" | "abstract_class_declaration" | "class") {
        return matches!(child.kind(), "class_heritage" | "class_body" | "decorator");
    }
    let allowed = (!is_js_field(kind) && kind != "method_definition") || child.kind() == "decorator";
    allowed
        || (child.kind() == "computed_property_name" && parent.child_by_field_name("name") == Some(child))
        || (is_js_field(kind) && parent.child_by_field_name("value") == Some(child) && has_static_modifier(parent))
}

fn has_static_modifier(parent: Node<'_>) -> bool {
    let mut cursor = parent.walk();
    parent.children(&mut cursor).any(|child| child.kind() == "static")
}

fn python_default_allowed(parent: Node<'_>, node: Node<'_>) -> bool {
    let Some(parameters) = parent.child_by_field_name("parameters") else {
        return false;
    };
    named_children(parameters)
        .into_iter()
        .filter(|child| child.kind().contains("default_"))
        .filter_map(|child| child.child_by_field_name("value"))
        .any(|value| value.start_byte() <= node.start_byte() && node.end_byte() <= value.end_byte())
}

fn generator_allowed(parent: Node<'_>, node: Node<'_>) -> bool {
    let iterable = named_children(parent)
        .into_iter()
        .find(|child| child.kind() == "for_in_clause")
        .and_then(|clause| clause.child_by_field_name("right"));
    iterable
        .is_some_and(|iterable| iterable.start_byte() <= node.start_byte() && node.end_byte() <= iterable.end_byte())
}

fn allows_python(parent: Node<'_>, child: Node<'_>, node: Node<'_>) -> bool {
    let kind = parent.kind();
    if matches!(kind, "assignment" | "class_definition") {
        let fields: &[&str] = [&["left", "right"], &["superclasses", "body"]][usize::from(kind == "class_definition")];
        return fields
            .iter()
            .any(|field| parent.child_by_field_name(field) == Some(child));
    }
    if matches!(kind, "function_definition" | "lambda") {
        return python_default_allowed(parent, node);
    }
    kind != "generator_expression" || generator_allowed(parent, node)
}

fn main_guard_blocks(parsed: &ParsedFile, current: Node<'_>, child: Node<'_>, guard: bool) -> bool {
    let condition = (guard && current.kind() == "if_statement")
        .then(|| current.child_by_field_name("condition"))
        .flatten();
    let main = condition.is_some_and(|condition| {
        MAIN_GUARD
            .as_ref()
            .is_some_and(|regex| regex.is_match(&parsed.compact_text(Some(condition))))
    });
    main && !children_by_field(current, "alternative").contains(&child)
}

fn blocks(parsed: &ParsedFile, current: Node<'_>, child: Node<'_>, node: Node<'_>, python: bool, guard: bool) -> bool {
    let stops = if python { PYTHON_STOP_TEXT } else { SCRIPT_STOP_TEXT };
    stops.split_whitespace().any(|kind| kind == current.kind())
        || main_guard_blocks(parsed, current, child, guard)
        || (python && !allows_python(current, child, node))
        || (!python && !allows_script(current, child))
}

pub(super) fn is_eager(parsed: &ParsedFile, node: Node<'_>, python: bool, guard: bool) -> bool {
    let mut child = node;
    let mut parent = node.parent();
    while let Some(current) = parent {
        if blocks(parsed, current, child, node, python, guard) {
            return false;
        }
        child = current;
        parent = current.parent();
    }
    true
}

pub(super) fn outside<'a>(nodes: Vec<Node<'a>>, skips: &[(usize, usize)]) -> Vec<Node<'a>> {
    if skips.is_empty() {
        return nodes;
    }
    nodes
        .into_iter()
        .filter(|node| {
            !skips
                .iter()
                .any(|(start, end)| *start <= node.start_byte() && node.start_byte() < *end)
        })
        .collect()
}

pub(super) fn deferred_ranges(parsed: &ParsedFile, python: bool) -> Vec<(usize, usize)> {
    let kind = ["method_definition", "function_definition"][usize::from(python)];
    let mut raw: Vec<(usize, usize)> = parsed
        .nodes_of(&[kind])
        .into_iter()
        .filter_map(|node| node.child_by_field_name("body"))
        .map(|body| (body.start_byte(), body.end_byte()))
        .collect();
    if !python {
        raw.extend(
            parsed
                .nodes_of(SCRIPT_DEFERRED_KINDS)
                .into_iter()
                .map(|node| (node.start_byte(), node.end_byte())),
        );
        raw.sort();
    }
    raw.into_iter().fold(Vec::new(), |mut merged, (start, end)| {
        if let Some(last) = merged.last_mut()
            && start <= last.1
        {
            last.1 = last.1.max(end);
        } else {
            merged.push((start, end));
        }
        merged
    })
}
