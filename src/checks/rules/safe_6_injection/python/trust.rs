use super::super::is_constant_reference;
use super::{Bindings, assigned_values};
use crate::syntax::calls::callee_of;
use crate::syntax::parsing::subtree_nodes;
use crate::syntax::python_calls::qualified_callee;
use crate::syntax::python_scopes::{defined_function, enclosing_scope, module_root, parameters, returned_values};
use crate::syntax::python_strings::interpolations;
use crate::syntax::{COMPREHENSION_KINDS, ParsedFile, named_children};
use std::sync::LazyLock;
use tree_sitter::Node;

const LITERAL_KINDS: &[&str] = &["integer", "float", "true", "false", "none"];
const BUILTIN_CONVERSIONS: &[&str] = &["int", "float", "len", "bool"];
const SQL_ESCAPING_APIS: &[&str] = &[
    "psycopg.sql.Identifier",
    "psycopg.sql.Literal",
    "psycopg2.sql.Identifier",
    "psycopg2.sql.Literal",
    "psycopg2.extensions.quote_ident",
];
const SHELL_ESCAPING_APIS: &[&str] = &["shlex.quote"];
const HTML_ESCAPING_APIS: &[&str] = &["html.escape", "markupsafe.escape", "markupsafe.Markup.escape"];
const PREPARER_METHODS: &[&str] = &["quote", "quote_identifier", "quote_schema"];
static ANY_ESCAPING_APIS: LazyLock<Vec<&'static str>> =
    LazyLock::new(|| [SQL_ESCAPING_APIS, SHELL_ESCAPING_APIS, HTML_ESCAPING_APIS].concat());

fn local_helper<'tree>(parsed: &ParsedFile, call: Node<'tree>) -> Option<Node<'tree>> {
    let function = call.child_by_field_name("function")?;
    if function.kind() != "identifier" {
        return None;
    }
    defined_function(&parsed.text, module_root(call), Some(parsed.node_text(function)))
}

fn enclosing_loops<'tree>(node: Node<'tree>) -> Vec<Node<'tree>> {
    let mut loops = Vec::new();
    let mut parent = node.parent();
    while let Some(ancestor) = parent {
        let clauses = if COMPREHENSION_KINDS.contains(&ancestor.kind()) {
            named_children(ancestor)
        } else {
            vec![ancestor]
        };
        loops.extend(
            clauses
                .into_iter()
                .filter(|clause| matches!(clause.kind(), "for_statement" | "for_in_clause")),
        );
        parent = ancestor.parent();
    }
    loops
}

fn is_constant_name(parsed: &ParsedFile, node: Node<'_>, bindings: &Bindings, context: &str) -> bool {
    let name = parsed.node_text(node);
    let sources: Vec<Node<'_>> = enclosing_loops(node)
        .into_iter()
        .filter(|loop_node| parsed.text_of(loop_node.child_by_field_name("left")) == Some(name))
        .filter_map(|loop_node| loop_node.child_by_field_name("right"))
        .filter(|source| !(source.start_byte() <= node.start_byte() && node.end_byte() <= source.end_byte()))
        .collect();
    if sources
        .into_iter()
        .any(|source| is_trusted(parsed, Some(source), bindings, context))
    {
        return true;
    }
    let scope = enclosing_scope(node);
    if parameters(&parsed.text, scope).contains_key(name) {
        return false;
    }
    let values = assigned_values(parsed, scope, name, node);
    if !values.is_empty() {
        return values
            .into_iter()
            .all(|value| is_trusted(parsed, Some(value), bindings, context));
    }
    is_constant_reference(name)
}

fn is_repeated_literal(parsed: &ParsedFile, node: Node<'_>, bindings: &Bindings, context: &str) -> bool {
    if parsed.text_of(node.child_by_field_name("operator")) != Some("*") {
        return false;
    }
    [node.child_by_field_name("left"), node.child_by_field_name("right")]
        .into_iter()
        .flatten()
        .any(|operand| operand.kind() == "list" && is_trusted(parsed, Some(operand), bindings, context))
}

fn is_escaping_helper(parsed: &ParsedFile, call: Node<'_>, bindings: &Bindings, context: &str) -> bool {
    let Some(helper) = local_helper(parsed, call) else {
        return false;
    };
    if helper.start_byte() <= call.start_byte() && call.start_byte() < helper.end_byte() {
        return false;
    }
    let returned = returned_values(helper);
    if returned.is_empty() {
        return false;
    }
    returned.into_iter().all(|value| {
        let Some(value) = value else {
            return false;
        };
        let recurses = subtree_nodes(value)
            .into_iter()
            .any(|child| child.kind() == "call" && local_helper(parsed, child).is_some());
        !recurses && is_trusted(parsed, Some(value), bindings, context)
    })
}

fn is_escaping_or_literal_join(parsed: &ParsedFile, node: Node<'_>, bindings: &Bindings, context: &str) -> bool {
    let (Some(function), Some(arguments)) = (
        node.child_by_field_name("function"),
        node.child_by_field_name("arguments"),
    ) else {
        return false;
    };
    let values: Vec<Node<'_>> = if arguments.kind() == "argument_list" {
        named_children(arguments)
    } else {
        vec![arguments]
    };
    let literal_join = function.kind() == "attribute"
        && parsed.text_of(function.child_by_field_name("attribute")) == Some("join")
        && is_trusted(parsed, function.child_by_field_name("object"), bindings, context)
        && values
            .iter()
            .all(|value| is_trusted(parsed, Some(*value), bindings, context));
    literal_join
        || is_escaping_api(parsed, node, bindings, context)
        || is_escaping_helper(parsed, node, bindings, context)
}

pub(super) fn is_trusted(parsed: &ParsedFile, node: Option<Node<'_>>, bindings: &Bindings, context: &str) -> bool {
    let Some(node) = node else {
        return false;
    };
    if LITERAL_KINDS.contains(&node.kind()) {
        return true;
    }
    match node.kind() {
        "string" | "concatenated_string" => interpolations(node)
            .into_iter()
            .all(|value| is_trusted(parsed, Some(value), bindings, context)),
        "list" | "tuple" | "set" | "parenthesized_expression" => named_children(node)
            .into_iter()
            .all(|child| is_trusted(parsed, Some(child), bindings, context)),
        kind if COMPREHENSION_KINDS.contains(&kind) => {
            is_trusted(parsed, node.child_by_field_name("body"), bindings, context)
        }
        "subscript" => is_trusted(parsed, node.child_by_field_name("value"), bindings, context),
        "attribute" => is_constant_reference(parsed.node_text(node)),
        "identifier" => is_constant_name(parsed, node, bindings, context),
        "binary_operator" => is_repeated_literal(parsed, node, bindings, context),
        "call" => is_escaping_or_literal_join(parsed, node, bindings, context),
        _ => false,
    }
}

fn is_identifier_preparer(parsed: &ParsedFile, receiver: Node<'_>) -> bool {
    if receiver.kind() == "attribute" {
        return parsed.text_of(receiver.child_by_field_name("attribute")) == Some("identifier_preparer");
    }
    if receiver.kind() != "identifier" {
        return false;
    }
    let values = assigned_values(parsed, enclosing_scope(receiver), parsed.node_text(receiver), receiver);
    !values.is_empty() && values.into_iter().all(|value| is_identifier_preparer(parsed, value))
}

pub(super) fn is_escaping_api(parsed: &ParsedFile, call: Node<'_>, bindings: &Bindings, context: &str) -> bool {
    let callee = callee_of(&parsed.text, call);
    let allowed = match context {
        "sql" => SQL_ESCAPING_APIS,
        "shell" => SHELL_ESCAPING_APIS,
        "eval" => &[],
        _ => ANY_ESCAPING_APIS.as_slice(),
    };
    if BUILTIN_CONVERSIONS.contains(&callee.as_ref())
        || qualified_callee(&callee, bindings).is_some_and(|qualified| allowed.contains(&qualified.as_str()))
    {
        return true;
    }
    if context != "sql" && context != "any" {
        return false;
    }
    let Some(function) = call.child_by_field_name("function") else {
        return false;
    };
    let receiver = function.child_by_field_name("object");
    PREPARER_METHODS.contains(&parsed.text_of(function.child_by_field_name("attribute")).unwrap_or(""))
        && receiver.is_some_and(|receiver| is_identifier_preparer(parsed, receiver))
}
