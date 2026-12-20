use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;
use tree_sitter::Node;

use crate::checks::composition::oop_and_imports::class_syntax::{
    STATELESS_CHECK_ID as CHECK_ID, STATELESS_MESSAGE as MESSAGE, dunder_name, python_docstring,
};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::{subtree_nodes, typed_subtree_nodes};
use crate::syntax::{ParsedFile, line_of, named_children};

const METHOD_KIND: &str = "function_definition";
const METHOD_DECORATORS: &[&str] = &["staticmethod", "classmethod"];
const NEUTRAL_MEMBER_KINDS: &[&str] = &["pass_statement", "comment"];
const STUB_STATEMENT_KINDS: &[&str] = &["pass_statement", "raise_statement", "comment", "ellipsis"];
static TEST_CLASS_NAME: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\ATest\w*\z").ok());

fn field_text<'a>(parsed: &'a ParsedFile, node: Node<'_>, field: &str) -> &'a str {
    parsed.text_of(node.child_by_field_name(field)).unwrap_or("")
}

fn stub_statement(node: Node<'_>) -> bool {
    let children = named_children(node);
    STUB_STATEMENT_KINDS.contains(&node.kind())
        || python_docstring(node)
        || (node.kind() == "expression_statement"
            && children.len() == 1
            && children
                .first()
                .is_some_and(|child| STUB_STATEMENT_KINDS.contains(&child.kind())))
}

fn free_method(parsed: &ParsedFile, method: Node<'_>, decorators: &HashSet<&str>) -> bool {
    let Some(body) = method.child_by_field_name("body") else {
        return false;
    };
    let name = field_text(parsed, method, "name");
    if dunder_name(name) || named_children(body).iter().all(|statement| stub_statement(*statement)) {
        return false;
    }
    if decorators.contains("staticmethod") {
        return true;
    }
    let parameters = method.child_by_field_name("parameters");
    let mut first = parameters.and_then(|params| named_children(params).first().copied());
    if first.is_some_and(|node| node.kind() == "typed_parameter") {
        first = first.and_then(|node| named_children(node).first().copied());
    }
    let receiver = first
        .filter(|node| node.kind() == "identifier")
        .map(|node| parsed.node_text(node));
    decorators.contains("classmethod")
        && receiver.is_some_and(|receiver| {
            !subtree_nodes(body)
                .iter()
                .any(|node| node.kind() == "identifier" && parsed.node_text(*node) == receiver)
        })
}

fn decorated_free_method(parsed: &ParsedFile, member: Node<'_>) -> bool {
    let Some(method) = member.child_by_field_name("definition") else {
        return false;
    };
    let decorators: HashSet<&str> = named_children(member)
        .into_iter()
        .filter(|child| child.kind() == "decorator")
        .filter_map(|child| named_children(child).first().copied())
        .map(|child| parsed.node_text(child))
        .collect();
    method.kind() == METHOD_KIND
        && decorators.iter().all(|d| METHOD_DECORATORS.contains(d))
        && free_method(parsed, method, &decorators)
}

fn free_member(parsed: &ParsedFile, member: Node<'_>) -> bool {
    match member.kind() {
        METHOD_KIND => free_method(parsed, member, &HashSet::new()),
        "decorated_definition" => decorated_free_method(parsed, member),
        kind => NEUTRAL_MEMBER_KINDS.contains(&kind) || python_docstring(member),
    }
}

fn extended_bases(parsed: &ParsedFile) -> HashSet<&str> {
    typed_subtree_nodes(parsed.root(), &["class_definition"])
        .into_iter()
        .filter_map(|node| node.child_by_field_name("superclasses"))
        .flat_map(named_children)
        .map(|base| {
            let text = parsed.node_text(base);
            text.rsplit_once('.').map_or(text, |(_, name)| name)
        })
        .collect()
}

fn plain_bases(parsed: &ParsedFile, node: Node<'_>) -> bool {
    node.child_by_field_name("superclasses").is_none_or(|bases| {
        named_children(bases)
            .iter()
            .all(|base| parsed.node_text(*base) == "object")
    })
}

fn stateless(parsed: &ParsedFile, node: Node<'_>) -> bool {
    if node.child_by_field_name("type_parameters").is_some() || !plain_bases(parsed, node) {
        return false;
    }
    let members = node.child_by_field_name("body").map_or_else(Vec::new, named_children);
    let names: Vec<&str> = members
        .iter()
        .filter_map(|member| {
            let method = member.child_by_field_name("definition").unwrap_or(*member);
            (method.kind() == METHOD_KIND).then(|| field_text(parsed, method, "name"))
        })
        .collect();
    let public = names.iter().filter(|name| !name.starts_with('_')).count();
    (public < names.len() || public == 1) && members.iter().all(|member| free_member(parsed, *member))
}

fn used_as_namespace(parsed: &ParsedFile, node: Node<'_>, name: &str) -> bool {
    let outside: Vec<_> = named_children(parsed.root())
        .into_iter()
        .filter(|child| *child != node && !parsed.node_text(*child).starts_with("__all__"))
        .flat_map(subtree_nodes)
        .collect();
    let mentioned = outside
        .iter()
        .any(|found| found.kind() == "string" && parsed.node_text(*found).contains(name));
    !mentioned
        && outside
            .iter()
            .filter(|found| found.kind() == "identifier" && parsed.node_text(**found) == name)
            .all(|found| {
                found.parent().is_some_and(|parent| {
                    parent.kind() == "attribute" && parent.child_by_field_name("object") == Some(*found)
                })
            })
}

fn class_finding<'a>(
    parsed: &'a ParsedFile,
    node: Node<'a>,
    extended: &mut Option<HashSet<&'a str>>,
) -> Option<Finding> {
    if node.kind() != "class_definition" {
        return None;
    }
    let name = field_text(parsed, node, "name");
    let test_class = TEST_CLASS_NAME.as_ref().is_some_and(|regex| regex.is_match(name));
    if (parsed.is_test && test_class) || !stateless(parsed, node) {
        return None;
    }
    let extended = extended.get_or_insert_with(|| extended_bases(parsed));
    if extended.contains(name) || !used_as_namespace(parsed, node, name) {
        return None;
    }
    Some(Finding::code(
        parsed.path.clone(),
        line_of(node),
        CHECK_ID,
        Severity::Warning,
        MESSAGE.replace("{name}", name),
    ))
}

pub(super) fn findings(parsed: &ParsedFile) -> Vec<Finding> {
    if !parsed.text.contains("class") || (!parsed.text.contains("staticmethod") && !parsed.text.contains("classmethod"))
    {
        return Vec::new();
    }
    let mut extended = None;
    named_children(parsed.root())
        .into_iter()
        .filter_map(|node| class_finding(parsed, node, &mut extended))
        .collect()
}
