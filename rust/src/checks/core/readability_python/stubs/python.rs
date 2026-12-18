use tree_sitter::Node;

use crate::reports::findings::{Finding, Severity};
use crate::syntax::ParsedFile;
use crate::syntax::calls::callee_of;

use super::super::contract::{children, finding, is_ellipsis, sole_statement};
use super::placeholder_return;

const NOT_IMPL_MSG: &str = concat!(
    "unimplemented production stub 'raise NotImplementedError'; implement the behavior or mark the interface ",
    "as @abstractmethod / Protocol"
);
const DUNDERS: &[&str] = &[
    "__enter__",
    "__exit__",
    "__aenter__",
    "__aexit__",
    "__del__",
    "__post_init__",
];
const BASES: &[&str] = &[
    "Protocol",
    "ABC",
    "ABCMeta",
    "Exception",
    "Error",
    "Warning",
    "TypedDict",
    "Enum",
];

fn enclosing_class(function: Node<'_>) -> Option<Node<'_>> {
    let parent = function.parent()?;
    let outer = parent
        .parent()
        .filter(|_| parent.kind() == "decorated_definition")
        .unwrap_or(parent);
    std::iter::successors(Some(outer), |node| node.parent())
        .find(|node| matches!(node.kind(), "class_definition" | "function_definition"))
        .filter(|node| node.kind() == "class_definition")
}

fn has_exempt_decorator(parsed: &ParsedFile, parent: Option<Node<'_>>) -> bool {
    let Some(decorated) = parent.filter(|node| node.kind() == "decorated_definition") else {
        return false;
    };
    children(decorated)
        .into_iter()
        .filter(|child| child.kind() == "decorator")
        .filter_map(|decorator| decorator.named_child(0))
        .any(|target| {
            let raw = parsed.node_text(target);
            let name = raw.split('(').next().unwrap_or(raw).rsplit('.').next().unwrap_or(raw);
            matches!(name, "abstractmethod" | "overload")
        })
}

fn has_exempt_base(parsed: &ParsedFile, class: Node<'_>) -> bool {
    let bases = class
        .child_by_field_name("superclasses")
        .map(|node| parsed.node_text(node))
        .unwrap_or("");
    BASES.iter().any(|base| bases.contains(base))
}

fn is_exempt_py_function(parsed: &ParsedFile, function: Node<'_>) -> bool {
    let name = function
        .child_by_field_name("name")
        .map_or("", |node| parsed.node_text(node));
    DUNDERS.contains(&name)
        || has_exempt_decorator(parsed, function.parent())
        || enclosing_class(function).is_some_and(|class| has_exempt_base(parsed, class))
}

fn stub_kind_of_py_body<'a>(parsed: &ParsedFile, function: Node<'a>) -> Option<(&'static str, Node<'a>)> {
    let only = sole_statement(function.child_by_field_name("body")?)?;
    if only.kind() == "pass_statement" {
        return Some(("pass", only));
    }
    if is_ellipsis(only) {
        return Some(("...", only));
    }
    if only.kind() != "raise_statement" {
        return None;
    }
    let exception = only.named_child(0)?;
    let name = if exception.kind() == "call" {
        callee_of(&parsed.text, exception)
    } else {
        parsed.node_text(exception).into()
    };
    (name.rsplit('.').next() == Some("NotImplementedError")).then_some(("NotImplementedError", only))
}

fn is_noop_none_method(parsed: &ParsedFile, function: Node<'_>) -> bool {
    function
        .child_by_field_name("return_type")
        .is_some_and(|return_type| parsed.node_text(return_type).trim() == "None")
        && enclosing_class(function).is_some()
}

fn python_function_stub(parsed: &ParsedFile, function: Node<'_>) -> Option<Finding> {
    if is_exempt_py_function(parsed, function) {
        return None;
    }
    let (kind, node) = stub_kind_of_py_body(parsed, function)?;
    if kind == "NotImplementedError" {
        return Some(finding(parsed, node, "STR-24", Severity::Error, NOT_IMPL_MSG));
    }
    if is_noop_none_method(parsed, function) {
        return None;
    }
    let name = function
        .child_by_field_name("name")
        .map_or("<anonymous>", |node| parsed.node_text(node));
    let message = format!(
        "placeholder stub body ('{kind}') in production function '{name}'; implement it or remove the dead stub"
    );
    Some(finding(parsed, node, "STR-24", Severity::Warning, message))
}

pub(super) fn python_stubs(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.path.ends_with(".pyi") {
        return Vec::new();
    }
    let mut findings: Vec<_> = parsed
        .nodes_of(&["function_definition"])
        .into_iter()
        .filter_map(|function| python_function_stub(parsed, function))
        .collect();
    findings.extend(
        parsed
            .nodes_of(&["return_statement"])
            .into_iter()
            .filter_map(|ret| placeholder_return(parsed, ret, &["string"])),
    );
    findings
}
