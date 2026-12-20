use tree_sitter::Node;

use super::limiters::{held_references, is_limiter};
use super::{Limiters, SPAWN_METHODS, TASK_WRAPPERS};
use crate::checks::boundaries::execution_a::common::{self, keyword_values, node_tail, positional_arguments};
use crate::syntax::calls::callee_of;
use crate::syntax::python_scopes::{
    CLASS_KIND, ancestors, defined_function, enclosing_functions, module_root, parameter_names, receiver_name,
};
use crate::syntax::{ParsedFile, named_children};

fn passed_argument<'a>(
    parsed: &ParsedFile,
    definition: Node<'a>,
    call: Option<Node<'a>>,
    name: &str,
) -> Option<Node<'a>> {
    let arguments = call.and_then(|call| call.child_by_field_name("arguments"))?;
    let values = named_children(arguments);
    let receiver = receiver_name(&parsed.text, definition);
    let parameters = parameter_names(&parsed.text, definition);
    let positional = positional_arguments(&values);
    let index = parameters
        .iter()
        .filter(|parameter| receiver.is_none_or(|receiver| parameter.as_str() != receiver))
        .position(|parameter| parameter == name)
        .unwrap_or(positional.len());
    positional
        .get(index)
        .copied()
        .or_else(|| keyword_values(parsed, &values).get(name).copied())
}

fn acquires_limiter(parsed: &ParsedFile, definition: Node<'_>, call: Option<Node<'_>>, limiters: &Limiters) -> bool {
    let Some(body) = definition.child_by_field_name("body") else {
        return false;
    };
    let parameters = parameter_names(&parsed.text, definition);
    held_references(parsed, body).into_iter().any(|reference| {
        let name = parsed.node_text(reference);
        let passed = parameters
            .iter()
            .any(|parameter| parameter == name)
            .then(|| passed_argument(parsed, definition, call, name))
            .flatten();
        is_limiter(parsed, reference, limiters) || passed.is_some_and(|passed| is_limiter(parsed, passed, limiters))
    })
}

fn fanned_call<'a>(parsed: &ParsedFile, element: Node<'a>, limiters: &Limiters) -> Node<'a> {
    let callee = callee_of(&parsed.text, element);
    let is_wrapper = common::qualified(&callee, &limiters.bindings)
        .is_some_and(|qualified| TASK_WRAPPERS.contains(&qualified.as_str()))
        || SPAWN_METHODS.contains(&callee.rsplit('.').next().unwrap_or(""));
    let inner = element
        .child_by_field_name("arguments")
        .and_then(|arguments| named_children(arguments).first().copied());
    match inner {
        Some(inner) if is_wrapper => fanned_call(parsed, inner, limiters),
        _ => element,
    }
}

fn coroutine_definition<'a>(parsed: &ParsedFile, reference: Node<'a>, site: Node<'a>) -> Option<Node<'a>> {
    if reference.kind() == "attribute" {
        let holder = ancestors(site).into_iter().find(|scope| scope.kind() == CLASS_KIND)?;
        return defined_function(&parsed.text, holder, Some(&node_tail(parsed, reference)));
    }
    let name = parsed.node_text(reference);
    enclosing_functions(site)
        .into_iter()
        .chain(std::iter::once(module_root(site)))
        .find_map(|scope| defined_function(&parsed.text, scope, Some(name)))
}

pub fn is_bounded_work(parsed: &ParsedFile, element: Node<'_>, limiters: &Limiters) -> bool {
    let call = fanned_call(parsed, element, limiters);
    if call.kind() != "call" {
        let definition = coroutine_definition(parsed, call, element);
        return definition.is_some_and(|definition| acquires_limiter(parsed, definition, None, limiters));
    }
    let callee = callee_of(&parsed.text, call);
    if common::qualified(&callee, &limiters.bindings).as_deref() == Some("asyncio.to_thread") {
        return true;
    }
    let Some(function) = call.child_by_field_name("function") else {
        return false;
    };
    coroutine_definition(parsed, function, element)
        .is_some_and(|definition| acquires_limiter(parsed, definition, Some(call), limiters))
}
