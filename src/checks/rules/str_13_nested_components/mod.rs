#[cfg(test)]
mod tests;

use rustc_hash::FxHashMap;
use tree_sitter::Node;

use crate::checks::definitions::{CheckLanguages, FileCheck, FileVisitor, FindingScope, NodeVisitor, VisitorFileCheck};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::{HOC_WRAPPERS, JSX_KINDS, node_text, returns_jsx};
use crate::syntax::{FUNCTION_KINDS, Language, ParsedFile, line_of};

const COMPONENT_FUNCTION_KINDS: &[&str] = &["function_declaration", "arrow_function", "function_expression"];

pub const CHECK: VisitorFileCheck = VisitorFileCheck {
    check: FileCheck {
        anchor: FindingScope::Line,
        check_id: "STR-13",
        title: "Nested React Components",
        summary: concat!(
            "PascalCase React components defined inside another React component in TSX/JSX, which remount and ",
            "drop state on every parent render."
        ),
        languages: CheckLanguages::ScriptOnly,
        run: check_nested_components,
    },
    visitor: NodeVisitor::Stateful {
        kinds: visitor_kinds,
        start: start_visitor,
    },
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = None;

const JSX_LANGUAGES: &[Language] = &[Language::Tsx, Language::JavaScript];
const MIN_NESTED_FUNCTIONS: usize = 2;
const COMPONENT_FIX: &str =
    "move the inner component to module scope so React does not remount it and lose state on every render";

fn is_component_name(name: &str) -> bool {
    name.chars().next().is_some_and(char::is_uppercase) && name.chars().any(char::is_lowercase)
}

fn hoc_call_node<'a>(text: &str, holder: Node<'a>, argument: Node<'a>) -> Option<Node<'a>> {
    if holder.kind() != "arguments" {
        return None;
    }
    let call = holder.parent().filter(|call| call.kind() == "call_expression")?;
    let mut cursor = holder.walk();
    let first = holder
        .named_children(&mut cursor)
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

fn has_enclosing_function(node: Node<'_>) -> bool {
    std::iter::successors(node.parent(), |current| current.parent())
        .any(|current| FUNCTION_KINDS.contains(&current.kind()))
}

fn component_name<'a>(
    parsed: &'a ParsedFile,
    node: Node<'_>,
    cache: &mut FxHashMap<usize, Option<&'a str>>,
) -> Option<&'a str> {
    if let Some(&cached) = cache.get(&node.id()) {
        return cached;
    }
    let name = parsed.script_function_name(node);
    let result = if !FUNCTION_KINDS.contains(&node.kind()) {
        None
    } else if name.is_some_and(is_component_name) && returns_jsx(node) {
        name
    } else if unwrap_hoc_holder(&parsed.text, node).is_some_and(|holder| holder.kind() == "export_statement")
        && returns_jsx(node)
    {
        Some("default")
    } else {
        None
    };
    cache.insert(node.id(), result);
    result
}

fn enclosing_component_name<'a>(
    parsed: &'a ParsedFile,
    node: Node<'_>,
    cache: &mut FxHashMap<usize, Option<&'a str>>,
) -> Option<&'a str> {
    std::iter::successors(node.parent(), |current| current.parent())
        .filter(|current| FUNCTION_KINDS.contains(&current.kind()))
        .find_map(|current| component_name(parsed, current, cache))
}

fn nested_component<'a>(
    parsed: &'a ParsedFile,
    node: Node<'_>,
    cache: &mut FxHashMap<usize, Option<&'a str>>,
) -> Option<Finding> {
    let name = parsed.script_function_name(node)?;
    if !is_component_name(name) || !has_enclosing_function(node) || !returns_jsx(node) {
        return None;
    }
    cache.insert(node.id(), Some(name));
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

fn visitor_kinds(language: Language) -> &'static [&'static str] {
    if JSX_LANGUAGES.contains(&language) {
        COMPONENT_FUNCTION_KINDS
    } else {
        &[]
    }
}

struct NestedComponentsVisitor<'a> {
    functions: Vec<Node<'a>>,
}

impl<'a> FileVisitor<'a> for NestedComponentsVisitor<'a> {
    fn visit(&mut self, _parsed: &'a ParsedFile, node: Node<'a>) {
        self.functions.push(node);
    }

    fn finish(self: Box<Self>, parsed: &'a ParsedFile, out: &mut Vec<Finding>) {
        if self.functions.len() < MIN_NESTED_FUNCTIONS {
            return;
        }
        let mut cache = FxHashMap::default();
        out.extend(
            self.functions
                .into_iter()
                .filter_map(|node| nested_component(parsed, node, &mut cache)),
        );
    }
}

fn start_visitor<'a>(parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    if !JSX_LANGUAGES.contains(&parsed.language)
        || !parsed.text.contains('<')
        || !JSX_KINDS.iter().any(|kind| parsed.has_kind(kind))
    {
        return None;
    }
    Some(Box::new(NestedComponentsVisitor { functions: Vec::new() }))
}

fn check_nested_components(parsed: &ParsedFile) -> Vec<Finding> {
    CHECK.visitor.run(parsed)
}
