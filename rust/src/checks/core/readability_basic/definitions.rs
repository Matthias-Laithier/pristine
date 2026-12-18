use rustc_hash::FxHashMap;
use tree_sitter::Node;

use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::{HOC_WRAPPERS, JSX_KINDS, is_docstring, node_text, returns_jsx};
use crate::syntax::{FUNCTION_KINDS, Language, ParsedFile, line_of, named_children};

pub const COMPONENTS_CHECK: FileCheck = FileCheck {
    check_id: "STR-13",
    title: "Nested React Components",
    summary: concat!(
        "PascalCase React components defined inside another React component in TSX/JSX, which remount and ",
        "drop state on every parent render."
    ),
    languages: CheckLanguages::ScriptOnly,
    run: check_nested_components,
};

pub const EMPTY_BODIES_CHECK: FileCheck = FileCheck {
    check_id: "STR-21",
    title: "No Empty Class or Function Bodies",
    summary: concat!(
        "Python classes and functions whose body contains only docstrings; add pass, ..., or real code. ",
        "A pass or ... marks an intentional empty body."
    ),
    languages: CheckLanguages::PythonOnly,
    run: check_empty_bodies,
};

const JSX_LANGUAGES: &[Language] = &[Language::Tsx, Language::JavaScript];
const MIN_NESTED_FUNCTIONS: usize = 2;
const COMPONENT_FIX: &str =
    "move the inner component to module scope so React does not remount it and lose state on every render";
const DEFINITION_KINDS: &[&str] = &["class_definition", "function_definition"];

fn is_component_name(name: &str) -> bool {
    name.chars().next().is_some_and(char::is_uppercase) && name.chars().any(char::is_lowercase)
}

fn hoc_call_node<'a>(text: &str, holder: Node<'a>, argument: Node<'a>) -> Option<Node<'a>> {
    if holder.kind() != "arguments" {
        return None;
    }
    let call = holder.parent().filter(|call| call.kind() == "call_expression")?;
    let first = named_children(holder)
        .into_iter()
        .find(|child| child.kind() != "comment");
    if first.map(|child| child.id()) != Some(argument.id()) {
        return None;
    }
    let function = call.child_by_field_name("function")?;
    HOC_WRAPPERS.contains(&node_text(text, function)).then_some(call)
}

fn unwrap_hoc_holder<'a>(text: &str, node: Node<'a>) -> Option<Node<'a>> {
    let mut current = node;
    let mut holder = node.parent();
    while let Some(container) = holder {
        if container.kind() == "parenthesized_expression" {
            current = container;
            holder = container.parent();
        } else if let Some(wrapped) = hoc_call_node(text, container, current) {
            current = wrapped;
            holder = wrapped.parent();
        } else {
            return Some(container);
        }
    }
    None
}

fn component_name(parsed: &ParsedFile, node: Node<'_>, cache: &mut FxHashMap<usize, Option<String>>) -> Option<String> {
    if let Some(cached) = cache.get(&node.id()) {
        return cached.clone();
    }
    let name = parsed.script_function_name(node);
    let result = if !FUNCTION_KINDS.contains(&node.kind()) {
        None
    } else if name.is_some_and(is_component_name) && returns_jsx(node) {
        name.map(str::to_string)
    } else if unwrap_hoc_holder(&parsed.text, node).is_some_and(|holder| holder.kind() == "export_statement")
        && returns_jsx(node)
    {
        Some("default".to_string())
    } else {
        None
    };
    cache.insert(node.id(), result.clone());
    result
}

fn enclosing_component_name(
    parsed: &ParsedFile,
    node: Node<'_>,
    cache: &mut FxHashMap<usize, Option<String>>,
) -> Option<String> {
    std::iter::successors(node.parent(), |current| current.parent())
        .filter(|current| FUNCTION_KINDS.contains(&current.kind()))
        .find_map(|current| component_name(parsed, current, cache))
}

fn nested_component(
    parsed: &ParsedFile,
    node: Node<'_>,
    cache: &mut FxHashMap<usize, Option<String>>,
) -> Option<Finding> {
    let name = parsed.script_function_name(node)?;
    if !is_component_name(name) || !returns_jsx(node) {
        return None;
    }
    cache.insert(node.id(), Some(name.to_string()));
    let parent = enclosing_component_name(parsed, node, cache)?;
    let message = format!("component '{name}' is defined inside '{parent}'; {COMPONENT_FIX}");
    Some(Finding::code(
        &parsed.path,
        line_of(node),
        "STR-13",
        Severity::Error,
        message,
    ))
}

fn check_nested_components(parsed: &ParsedFile) -> Vec<Finding> {
    if !JSX_LANGUAGES.contains(&parsed.language)
        || !parsed.text.contains('<')
        || !JSX_KINDS.iter().any(|kind| parsed.has_kind(kind))
    {
        return Vec::new();
    }
    let functions = parsed.nodes_of(&["function_declaration", "arrow_function", "function_expression"]);
    if functions.len() < MIN_NESTED_FUNCTIONS {
        return Vec::new();
    }
    let mut cache = FxHashMap::default();
    functions
        .into_iter()
        .filter_map(|node| nested_component(parsed, node, &mut cache))
        .collect()
}

fn is_docstring_statement(statement: Node<'_>) -> bool {
    if statement.kind() != "expression_statement" {
        return is_docstring(statement);
    }
    named_children(statement).first().copied().is_some_and(is_docstring)
}

fn is_empty_body(node: Node<'_>) -> bool {
    let Some(body) = node.child_by_field_name("body") else {
        return true;
    };
    named_children(body)
        .into_iter()
        .filter(|child| child.kind() != "comment")
        .all(|statement| is_docstring_statement(statement))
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
    if parsed.language != Language::Python {
        return Vec::new();
    }
    parsed
        .nodes_of(DEFINITION_KINDS)
        .into_iter()
        .filter(|node| is_empty_body(*node))
        .map(|node| empty_body_finding(parsed, node))
        .collect()
}
