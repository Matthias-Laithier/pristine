use tree_sitter::Node;

use super::{MAPPING_VIEWS, PyCtx, SIZE_CALLS, TIMEOUT_ARGUMENTS, TRANSPARENT_WRAPPERS, loop_clauses};
use crate::checks::boundaries::execution_a::common;
use crate::syntax::calls::callee_of;
use crate::syntax::python_scopes::{
    assigned_values, enclosing_functions, module_root, named_parameters, parameter_names, receiver_name,
};
use crate::syntax::{COMPREHENSION_KINDS, ParsedFile, named_children};

fn loop_iterables(loop_node: Node<'_>) -> Vec<Node<'_>> {
    if loop_node.kind() == "call" {
        return loop_node
            .child_by_field_name("arguments")
            .map_or_else(Vec::new, |arguments| {
                named_children(arguments).into_iter().skip(1).collect()
            });
    }
    loop_clauses(loop_node)
        .into_iter()
        .filter_map(|clause| clause.child_by_field_name("right"))
        .collect()
}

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
    let arguments = children
        .last()
        .filter(|_| children.len() > 1)
        .map(|last| named_children(*last))
        .unwrap_or_default();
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
            let parameter = enclosing_functions(value)
                .into_iter()
                .find_map(|function| named_parameters(&parsed.text, function).get(name).copied());
            if let Some(param) = parameter {
                return is_size_type(parsed, param.child_by_field_name("type"))
                    || matches!(param.child_by_field_name("value"), Some(default) if default.kind() == "integer");
            }
            let module_values = assigned_values(&parsed.text, module_root(value), name);
            !module_values.is_empty() && module_values.iter().all(|value| value.kind() == "integer")
        }
        _ => false,
    }
}

fn passes_size(parsed: &ParsedFile, call: Node<'_>) -> bool {
    call.child_by_field_name("arguments").is_some_and(|arguments| {
        named_children(arguments).into_iter().any(|argument| {
            let name = parsed.node_text(argument.child_by_field_name("name").unwrap_or(argument));
            let value = argument.child_by_field_name("value").unwrap_or(argument);
            !TIMEOUT_ARGUMENTS.contains(&name) && is_size(parsed, value)
        })
    })
}

fn collection_of<'a>(parsed: &ParsedFile, iterable: Node<'a>) -> Node<'a> {
    let mut current = iterable;
    while current.kind() == "call" {
        let callee = callee_of(&parsed.text, current);
        if !TRANSPARENT_WRAPPERS.contains(&callee.as_ref()) {
            break;
        }
        let Some(first) = current
            .child_by_field_name("arguments")
            .and_then(|arguments| named_children(arguments).first().copied())
        else {
            break;
        };
        current = first;
    }
    current
}

pub fn unbounded_collection<'a>(ctx: &PyCtx<'_>, loop_node: Node<'a>) -> Option<Node<'a>> {
    loop_iterables(loop_node)
        .into_iter()
        .find(|iterable| is_data(ctx, Some(*iterable)))
}

fn is_data(ctx: &PyCtx<'_>, node: Option<Node<'_>>) -> bool {
    let Some(node) = node else {
        return false;
    };
    let collection = collection_of(ctx.parsed, node);
    match collection.kind() {
        "await" => is_awaited_load(ctx, collection),
        "call" => collection.child_by_field_name("function").is_some_and(|function| {
            let attribute = ctx
                .parsed
                .text_of(function.child_by_field_name("attribute"))
                .unwrap_or("");
            function.kind() == "attribute"
                && MAPPING_VIEWS.contains(&attribute)
                && is_data(ctx, function.child_by_field_name("object"))
        }),
        kind if COMPREHENSION_KINDS.contains(&kind) => named_children(collection)
            .into_iter()
            .filter(|child| child.kind() == "for_in_clause")
            .any(|clause| is_data(ctx, clause.child_by_field_name("right"))),
        "identifier" => is_data_name(ctx, collection),
        _ => false,
    }
}

fn is_imported_load(ctx: &PyCtx<'_>, awaited: Node<'_>) -> bool {
    let Some(function) = awaited.child_by_field_name("function") else {
        return false;
    };
    if function.kind() == "identifier" {
        return ctx.imported.contains(ctx.parsed.node_text(function)) && !passes_size(ctx.parsed, awaited);
    }
    let receiver = function
        .child_by_field_name("object")
        .filter(|_| function.kind() == "attribute");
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

fn is_awaited_load(ctx: &PyCtx<'_>, node: Node<'_>) -> bool {
    let Some(awaited) = named_children(node)
        .first()
        .copied()
        .filter(|node| node.kind() == "call")
    else {
        return false;
    };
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
    is_imported_load(ctx, awaited)
}

fn is_data_name(ctx: &PyCtx<'_>, node: Node<'_>) -> bool {
    let name = ctx.parsed.node_text(node);
    let mut earlier: Vec<Node<'_>> = Vec::new();
    for function in enclosing_functions(node) {
        if parameter_names(&ctx.parsed.text, function).contains(&name.to_string()) {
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
