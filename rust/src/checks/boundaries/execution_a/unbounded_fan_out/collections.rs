//! Collections that hold an unbounded external load.

use rustc_hash::FxHashSet;
use tree_sitter::Node;

use super::super::common;
use super::PyCtx;
use crate::syntax::calls::callee_of;
use crate::syntax::parsing::subtree_nodes;
use crate::syntax::python_scopes::{
    assigned_values, enclosing_functions, module_root, named_parameters, parameter_names, receiver_name,
};
use crate::syntax::{COMPREHENSION_KINDS, ParsedFile, named_children};

const TRANSPARENT_WRAPPERS: &[&str] = &["enumerate", "sorted", "reversed", "list", "tuple", "set"];
const LOOP_CLAUSE_KINDS: &[&str] = &["for_statement", "for_in_clause"];
const MAPPING_VIEWS: &[&str] = &["items", "keys", "values"];
const TIMEOUT_ARGUMENTS: &[&str] = &[
    "timeout",
    "deadline",
    "connect_timeout",
    "read_timeout",
    "write_timeout",
    "pool_timeout",
];
const SIZE_CALLS: &[&str] = &["min", "max"];

fn is_size_type(parsed: &ParsedFile, annotation: Option<Node<'_>>) -> bool {
    let Some(declared) = annotation.and_then(|annotation| named_children(annotation).first().copied()) else {
        return false;
    };
    if declared.kind() != "generic_type" {
        return parsed.node_text(declared) == "int";
    }
    let children = named_children(declared);
    let Some(holder) = children.first().copied() else {
        return false;
    };
    let arguments: Vec<Node<'_>> = if children.len() > 1 {
        children.last().map(|last| named_children(*last)).unwrap_or_default()
    } else {
        Vec::new()
    };
    matches!(parsed.node_text(holder), "Annotated" | "typing.Annotated")
        && arguments
            .first()
            .is_some_and(|first| is_size_type(parsed, Some(*first)))
}

fn is_size(parsed: &ParsedFile, value: Node<'_>) -> bool {
    match value.kind() {
        "integer" => true,
        "call" => {
            let callee = callee_of(&parsed.text, value);
            SIZE_CALLS.contains(&callee.as_ref()) && passes_size(parsed, value)
        }
        "identifier" => {
            let name = parsed.node_text(value);
            for function in enclosing_functions(value) {
                let params = named_parameters(&parsed.text, function);
                if let Some(param) = params.get(name) {
                    let default = param.child_by_field_name("value");
                    return is_size_type(parsed, param.child_by_field_name("type"))
                        || default.is_some_and(|default| default.kind() == "integer");
                }
            }
            let module_values = assigned_values(&parsed.text, module_root(value), name);
            !module_values.is_empty() && module_values.iter().all(|value| value.kind() == "integer")
        }
        _ => false,
    }
}

fn passes_size(parsed: &ParsedFile, call: Node<'_>) -> bool {
    let Some(arguments) = call.child_by_field_name("arguments") else {
        return false;
    };
    named_children(arguments).into_iter().any(|argument| {
        let name = parsed.node_text(argument.child_by_field_name("name").unwrap_or(argument));
        let value = argument.child_by_field_name("value").unwrap_or(argument);
        !TIMEOUT_ARGUMENTS.contains(&name) && is_size(parsed, value)
    })
}

fn collection_of<'a>(parsed: &ParsedFile, iterable: Node<'a>) -> Node<'a> {
    let mut current = iterable;
    while current.kind() == "call" {
        let callee = callee_of(&parsed.text, current);
        if !TRANSPARENT_WRAPPERS.contains(&callee.as_ref()) {
            break;
        }
        let Some(arguments) = current.child_by_field_name("arguments") else {
            break;
        };
        let Some(first) = named_children(arguments).first().copied() else {
            break;
        };
        current = first;
    }
    current
}

fn loop_iterables(loop_node: Node<'_>) -> Vec<Node<'_>> {
    if loop_node.kind() == "call" {
        return loop_node
            .child_by_field_name("arguments")
            .map(|arguments| named_children(arguments).into_iter().skip(1).collect())
            .unwrap_or_default();
    }
    let clauses = if loop_node.kind() == "for_statement" {
        vec![loop_node]
    } else {
        named_children(loop_node)
    };
    clauses
        .into_iter()
        .filter(|clause| LOOP_CLAUSE_KINDS.contains(&clause.kind()))
        .filter_map(|clause| clause.child_by_field_name("right"))
        .collect()
}

pub(crate) fn loop_variables(parsed: &ParsedFile, loop_node: Node<'_>) -> FxHashSet<String> {
    let clauses = if loop_node.kind() == "for_statement" {
        vec![loop_node]
    } else {
        named_children(loop_node)
    };
    clauses
        .into_iter()
        .filter(|clause| LOOP_CLAUSE_KINDS.contains(&clause.kind()))
        .filter_map(|clause| clause.child_by_field_name("left"))
        .flat_map(subtree_nodes)
        .filter(|node| node.kind() == "identifier")
        .map(|node| parsed.node_text(node).to_string())
        .collect()
}

pub(crate) fn unbounded_collection<'a>(ctx: &PyCtx<'_>, loop_node: Node<'a>) -> Option<Node<'a>> {
    loop_iterables(loop_node)
        .into_iter()
        .find(|iterable| is_data(ctx, Some(*iterable)))
}

pub(crate) fn is_data(ctx: &PyCtx<'_>, node: Option<Node<'_>>) -> bool {
    let Some(node) = node else {
        return false;
    };
    let collection = collection_of(ctx.parsed, node);
    match collection.kind() {
        "await" => is_awaited_load(ctx, collection),
        "call" => is_mapping_view(ctx, collection),
        kind if COMPREHENSION_KINDS.contains(&kind) => named_children(collection)
            .into_iter()
            .filter(|child| child.kind() == "for_in_clause")
            .any(|clause| is_data(ctx, clause.child_by_field_name("right"))),
        "identifier" => is_data_name(ctx, collection),
        _ => false,
    }
}

fn is_awaited_load(ctx: &PyCtx<'_>, node: Node<'_>) -> bool {
    let Some(awaited) = named_children(node).first().copied() else {
        return false;
    };
    if awaited.kind() != "call" {
        return false;
    }
    let callee = callee_of(&ctx.parsed.text, awaited);
    if common::qualified(&callee, &ctx.bindings).as_deref() == Some("asyncio.gather") {
        let Some(arguments) = awaited.child_by_field_name("arguments") else {
            return false;
        };
        return named_children(arguments)
            .into_iter()
            .filter(|argument| argument.kind() == "list_splat")
            .filter_map(|argument| named_children(argument).first().copied())
            .flat_map(loop_iterables)
            .any(|iterable| is_data(ctx, Some(iterable)));
    }
    let Some(function) = awaited.child_by_field_name("function") else {
        return false;
    };
    if function.kind() == "identifier" {
        return ctx.imported.contains(ctx.parsed.node_text(function)) && !passes_size(ctx.parsed, awaited);
    }
    let receiver = (function.kind() == "attribute")
        .then(|| function.child_by_field_name("object"))
        .flatten();
    let Some(receiver) = receiver else {
        return false;
    };
    let name = (receiver.kind() == "identifier").then(|| ctx.parsed.node_text(receiver));
    let shadowed = name.is_some_and(|name| {
        enclosing_functions(receiver)
            .iter()
            .any(|function| receiver_name(&ctx.parsed.text, *function) == Some(name))
    });
    !shadowed && !passes_size(ctx.parsed, awaited)
}

fn is_mapping_view(ctx: &PyCtx<'_>, node: Node<'_>) -> bool {
    let Some(function) = node.child_by_field_name("function") else {
        return false;
    };
    if function.kind() != "attribute" {
        return false;
    }
    let attribute = ctx
        .parsed
        .text_of(function.child_by_field_name("attribute"))
        .unwrap_or("");
    MAPPING_VIEWS.contains(&attribute) && is_data(ctx, function.child_by_field_name("object"))
}

fn is_data_name(ctx: &PyCtx<'_>, node: Node<'_>) -> bool {
    let name = ctx.parsed.node_text(node);
    let mut earlier: Vec<Node<'_>> = Vec::new();
    for function in enclosing_functions(node) {
        if parameter_names(&ctx.parsed.text, function)
            .iter()
            .any(|parameter| parameter == name)
        {
            return false;
        }
        earlier = assigned_values(&ctx.parsed.text, function, name)
            .into_iter()
            .filter(|value| value.end_byte() < node.start_byte())
            .collect();
        if !earlier.is_empty() {
            break;
        }
    }
    !earlier.is_empty() && earlier.into_iter().all(|value| is_data(ctx, Some(value)))
}
