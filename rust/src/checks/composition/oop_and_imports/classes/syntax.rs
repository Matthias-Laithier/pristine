use std::collections::HashMap;
use std::sync::LazyLock;

use regex::Regex;
use tree_sitter::Node;

use crate::syntax::parsing::{is_docstring, unwrapped};
use crate::syntax::{ParsedFile, named_children};

pub(super) type Methods<'a> = HashMap<&'a str, Node<'a>>;
const EXCLUDED_MODS: &[&str] = &[
    "static",
    "get",
    "set",
    "decorator",
    "accessibility_modifier",
    "abstract",
];

pub(super) const ALL_SCRIPT_CLASSES: &[&str] = &["class_declaration", "class", "abstract_class_declaration"];
pub(super) const STATELESS_CHECK_ID: &str = "DEP-2";
pub(super) const STATELESS_MESSAGE: &str =
    "class '{name}' only groups functions that need no instance; make them module-level functions";

const EXTENSION_SUFFIXES: &[&str] = &["Base", "Mixin", "Abstract", "Interface", "Protocol", "Default"];
static DUNDER_NAME: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\A__\w+__\z").ok());

pub(super) fn children<'a>(node: Node<'a>) -> Vec<Node<'a>> {
    node.children(&mut node.walk()).collect()
}

pub(super) fn extension_name(name: &str) -> bool {
    let head = name.split_once('\n').map_or(name, |(head, _)| head);
    name.starts_with('_') || EXTENSION_SUFFIXES.iter().any(|suffix| head.contains(suffix))
}

pub(super) fn dunder_name(name: &str) -> bool {
    DUNDER_NAME.as_ref().is_some_and(|regex| regex.is_match(name))
}

pub(super) fn module_classes<'a>(parsed: &'a ParsedFile, kinds: &[&str]) -> HashMap<&'a str, Node<'a>> {
    named_children(parsed.root())
        .into_iter()
        .map(unwrapped)
        .filter(|node| kinds.contains(&node.kind()))
        .map(|node| (parsed.text_of(node.child_by_field_name("name")).unwrap_or(""), node))
        .collect()
}

pub(super) fn base_name<'a>(parsed: &'a ParsedFile, node: Node<'_>) -> Option<&'a str> {
    let holder = named_children(node)
        .into_iter()
        .find(|child| child.kind() == "class_heritage")?;
    let mut clauses = named_children(holder)
        .into_iter()
        .filter(|child| matches!(child.kind(), "extends_clause" | "identifier"));
    let clause = clauses.next()?;
    if clauses.next().is_some() {
        return None;
    }
    if clause.kind() == "identifier" {
        return Some(parsed.node_text(clause));
    }
    let value = clause.child_by_field_name("value")?;
    (value.kind() == "identifier").then(|| parsed.node_text(value))
}

pub(super) fn body_children<'a>(node: Node<'a>) -> Vec<Node<'a>> {
    node.child_by_field_name("body").map_or_else(Vec::new, |body| {
        named_children(body)
            .into_iter()
            .filter(|child| child.kind() != "comment")
            .collect()
    })
}

pub(super) fn plain_header(node: Node<'_>) -> bool {
    node.kind() == "class_declaration"
        && !named_children(node)
            .iter()
            .any(|child| matches!(child.kind(), "class_heritage" | "decorator"))
        && node.child_by_field_name("type_parameters").is_none()
        && !node
            .parent()
            .is_some_and(|parent| named_children(parent).iter().any(|child| child.kind() == "decorator"))
}

pub(super) fn python_docstring(node: Node<'_>) -> bool {
    is_docstring(node) || named_children(node).first().is_some_and(|child| is_docstring(*child))
}

fn method_member<'a>(parsed: &'a ParsedFile, member: Node<'a>, python: bool) -> Option<(&'a str, Node<'a>)> {
    let name = member.child_by_field_name("name")?;
    let text = parsed.node_text(name);
    let valid = if python {
        member.kind() == "function_definition" && !dunder_name(text)
    } else {
        member.kind() == "method_definition"
            && name.kind() == "property_identifier"
            && text != "constructor"
            && !children(member)
                .iter()
                .any(|child| EXCLUDED_MODS.contains(&child.kind()))
    };
    valid.then_some((text, member))
}

pub(super) fn methods<'a>(parsed: &'a ParsedFile, node: Node<'a>, python: bool) -> Methods<'a> {
    let Some(body) = node.child_by_field_name("body") else {
        return Methods::new();
    };
    named_children(body)
        .into_iter()
        .map(unwrapped)
        .filter_map(|member| method_member(parsed, member, python))
        .collect()
}
