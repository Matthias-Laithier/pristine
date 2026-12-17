use rustc_hash::FxHashMap;
use tree_sitter::Node;

use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::{HOC_WRAPPERS, JSX_KINDS, node_text, returns_jsx};
use crate::syntax::{FUNCTION_KINDS, Language, ParsedFile, line_of, named_children};

pub const CHECK_ID: &str = "STR-13";
const JSX_LANGUAGES: &[Language] = &[Language::Tsx, Language::JavaScript];
const MIN_NESTED_FUNCTIONS: usize = 2;
const FIX: &str =
    "move the inner component to module scope so React does not remount it and lose state on every render";

fn is_component_name(name: &str) -> bool {
    let mut characters = name.chars();
    characters.next().is_some_and(char::is_uppercase) && name.chars().any(char::is_lowercase)
}

fn hoc_call_node<'a>(text: &str, holder: Node<'a>, argument: Node<'a>) -> Option<Node<'a>> {
    if holder.kind() != "arguments" {
        return None;
    }
    let call = holder.parent()?;
    if call.kind() != "call_expression" {
        return None;
    }
    let arguments: Vec<Node<'a>> = named_children(holder)
        .into_iter()
        .filter(|child| child.kind() != "comment")
        .collect();
    if arguments.first().map(|child| child.id()) != Some(argument.id()) {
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
    if !FUNCTION_KINDS.contains(&node.kind()) {
        cache.insert(node.id(), None);
        return None;
    }
    let name = parsed.script_function_name(node);
    let result = if name.is_some_and(is_component_name) && returns_jsx(node) {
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
    let mut holder = node.parent();
    while let Some(current) = holder {
        if FUNCTION_KINDS.contains(&current.kind())
            && let Some(name) = component_name(parsed, current, cache)
        {
            return Some(name);
        }
        holder = current.parent();
    }
    None
}

fn check_nested_components(parsed: &ParsedFile) -> Vec<Finding> {
    if !JSX_LANGUAGES.contains(&parsed.language) {
        return Vec::new();
    }
    if !parsed.text.contains('<') || !JSX_KINDS.iter().any(|kind| parsed.has_kind(kind)) {
        return Vec::new();
    }
    let functions = parsed.nodes_of(&["function_declaration", "arrow_function", "function_expression"]);
    if functions.len() < MIN_NESTED_FUNCTIONS {
        return Vec::new();
    }
    let mut cache: FxHashMap<usize, Option<String>> = FxHashMap::default();
    let mut findings = Vec::new();
    for node in functions {
        let Some(name) = parsed.script_function_name(node) else {
            continue;
        };
        if !is_component_name(name) || !returns_jsx(node) {
            continue;
        }
        cache.insert(node.id(), Some(name.to_string()));
        if let Some(parent_name) = enclosing_component_name(parsed, node, &mut cache) {
            findings.push(Finding::code(
                &parsed.path,
                line_of(node),
                CHECK_ID,
                Severity::Error,
                format!("component '{name}' is defined inside '{parent_name}'; {FIX}"),
            ));
        }
    }
    findings
}

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "Nested React Components",
    summary: "PascalCase React components defined inside another React component in TSX/JSX, which remount and \
              drop state on every parent render.",
    languages: CheckLanguages::ScriptOnly,
    run: check_nested_components,
};
