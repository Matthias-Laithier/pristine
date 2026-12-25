use tree_sitter::Node;

use super::super::is_constant_reference;
use super::escaping::{is_escaping_api, property_field};
use crate::clients::script_calls::bound_names;
use crate::syntax::fields::{child_by_field_id, field_ids};
use crate::syntax::parsing::module_statements;
use crate::syntax::python_scopes::ancestors;
use crate::syntax::{FUNCTION_KINDS, ParsedFile, named_children};

const LITERAL_KINDS: &[&str] = &["string", "number", "true", "false", "null", "undefined"];
const BUILT_KINDS: &[&str] = &["template_string", "binary_expression"];
const TEXT_KINDS: &[&str] = &["string_fragment", "escape_sequence"];
fn call_parts<'a>(parsed: &'a ParsedFile, node: Node<'a>) -> (Option<Node<'a>>, Option<&'a str>, Vec<Node<'a>>) {
    let fields = field_ids(parsed.language);
    let listed = child_by_field_id(node, fields.arguments)
        .map(named_children)
        .unwrap_or_default();
    let function = child_by_field_id(node, fields.function).filter(|function| function.kind() == "member_expression");
    let Some(function) = function else {
        return (None, None, listed);
    };
    let receiver = child_by_field_id(function, fields.object);
    (
        receiver,
        parsed.text_of(child_by_field_id(function, property_field(parsed.language))),
        listed,
    )
}

fn is_literal_sequence(parsed: &ParsedFile, node: Node<'_>) -> bool {
    if node.kind() == "array" {
        return is_trusted(parsed, node);
    }
    let (_, method, args) = if node.kind() == "call_expression" {
        call_parts(parsed, node)
    } else {
        (None, None, Vec::new())
    };
    if method == Some("fill") {
        return args.into_iter().all(|arg| is_trusted(parsed, arg));
    }
    let body_field = field_ids(parsed.language).body;
    let bodies: Vec<Node<'_>> = args
        .into_iter()
        .filter(|arg| arg.kind() == "arrow_function")
        .filter_map(|arg| child_by_field_id(arg, body_field))
        .collect();
    method == Some("map") && bodies.len() == 1 && is_trusted(parsed, bodies[0])
}

fn is_escaping_call(parsed: &ParsedFile, node: Node<'_>) -> bool {
    if is_escaping_api(parsed, node) {
        return true;
    }
    let (receiver, method, args) = call_parts(parsed, node);
    method == Some("join")
        && receiver.is_some_and(|receiver| is_literal_sequence(parsed, receiver))
        && args.into_iter().all(|arg| is_trusted(parsed, arg))
}

fn is_literal_composite(parsed: &ParsedFile, node: Node<'_>) -> bool {
    let mut cursor = node.walk();
    node.named_children(&mut cursor)
        .filter(|child| !TEXT_KINDS.contains(&child.kind()))
        .all(|child| is_trusted(parsed, child))
}

fn scope_declarations<'a>(parsed: &ParsedFile, scope: Node<'a>, use_node: Node<'a>) -> Vec<Node<'a>> {
    let fields = field_ids(parsed.language);
    let use_name = parsed.node_text(use_node);
    named_children(scope)
        .into_iter()
        .filter(|statement| statement.kind() == "lexical_declaration")
        .filter(|statement| statement.child(0).is_some_and(|child| child.kind() == "const"))
        .filter(|statement| statement.end_byte() < use_node.start_byte())
        .flat_map(named_children)
        .filter(|declaration| parsed.text_of(child_by_field_id(*declaration, fields.name)) == Some(use_name))
        .filter_map(|declaration| child_by_field_id(declaration, fields.value))
        .collect()
}

fn declared_values<'a>(parsed: &ParsedFile, use_node: Node<'a>) -> Vec<Node<'a>> {
    ancestors(use_node)
        .into_iter()
        .find_map(|scope| {
            let values = scope_declarations(parsed, scope, use_node);
            (!values.is_empty()).then_some(values)
        })
        .unwrap_or_default()
}

fn is_pure_literal(node: Option<Node<'_>>) -> bool {
    let Some(node) = node else {
        return false;
    };
    if node.kind() != "template_string" {
        return LITERAL_KINDS.contains(&node.kind());
    }
    let mut cursor = node.walk();
    node.named_children(&mut cursor)
        .all(|child| TEXT_KINDS.contains(&child.kind()))
}

fn is_module_literal_name(parsed: &ParsedFile, name: &str) -> bool {
    let fields = field_ids(parsed.language);
    let statements = module_statements(parsed.root()).into_iter();
    statements
        .filter(|statement| statement.child(0).is_some_and(|child| child.kind() == "const"))
        .any(|statement| {
            named_children(statement).into_iter().any(|declaration| {
                parsed.text_of(child_by_field_id(declaration, fields.name)) == Some(name)
                    && is_pure_literal(child_by_field_id(declaration, fields.value))
            })
        })
}

fn is_script_param(parsed: &ParsedFile, node: Node<'_>, name: &str) -> bool {
    let fields = field_ids(parsed.language);
    let scopes = ancestors(node)
        .into_iter()
        .filter(|scope| FUNCTION_KINDS.contains(&scope.kind()));
    scopes.into_iter().any(|scope| {
        let params = child_by_field_id(scope, fields.parameters).or_else(|| child_by_field_id(scope, fields.parameter));
        bound_names(parsed, params).contains(name)
    })
}

fn is_constant_name(parsed: &ParsedFile, node: Node<'_>) -> bool {
    let text = parsed.node_text(node);
    if node.kind() != "identifier" {
        return is_constant_reference(text);
    }
    if is_module_literal_name(parsed, text) {
        return true;
    }
    if is_script_param(parsed, node, text) {
        return false;
    }
    let values = declared_values(parsed, node);
    if !values.is_empty() {
        return values.into_iter().all(|value| is_trusted(parsed, value));
    }
    is_constant_reference(text)
}

pub(super) fn all_trusted(parsed: &ParsedFile, nodes: &[Node<'_>]) -> bool {
    nodes.iter().all(|value| is_trusted(parsed, *value))
}

pub(super) fn is_built(parsed: &ParsedFile, node: Node<'_>) -> bool {
    if BUILT_KINDS.contains(&node.kind()) {
        return !is_trusted(parsed, node);
    }
    if node.kind() != "identifier" {
        return false;
    }
    declared_values(parsed, node)
        .into_iter()
        .any(|value| BUILT_KINDS.contains(&value.kind()) && !is_trusted(parsed, value))
}

pub(super) fn is_trusted(parsed: &ParsedFile, node: Node<'_>) -> bool {
    if LITERAL_KINDS.contains(&node.kind()) {
        return true;
    }
    match node.kind() {
        "identifier" | "member_expression" => is_constant_name(parsed, node),
        "call_expression" => is_escaping_call(parsed, node),
        "array" | "parenthesized_expression" | "binary_expression" | "template_substitution" | "template_string" => {
            is_literal_composite(parsed, node)
        }
        _ => false,
    }
}
