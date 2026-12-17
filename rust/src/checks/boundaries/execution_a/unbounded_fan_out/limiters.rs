//! Concurrency limits held by fanned work.

use rustc_hash::FxHashSet;
use tree_sitter::Node;

use super::common::{self, Bindings, keyword_values, positional_arguments};
use crate::syntax::calls::callee_of;
use crate::syntax::parsing::{is_async, subtree_nodes};
use crate::syntax::python_scopes::{
    ASSIGNMENT_KIND, CLASS_KIND, FUNCTION_KIND, ancestors, defined_function, enclosing_functions, module_root,
    parameter_names, receiver_name,
};
use crate::syntax::{ParsedFile, named_children};

const LIMITER_FACTORIES: &[&str] = &[
    "asyncio.Semaphore",
    "asyncio.BoundedSemaphore",
    "asyncio.Queue",
    "anyio.Semaphore",
    "anyio.CapacityLimiter",
];
const ACQUIRING_METHODS: &[&str] = &["acquire", "get"];
const POOLED_CALLS: &[&str] = &["asyncio.to_thread"];
const TASK_WRAPPERS: &[&str] = &["asyncio.create_task", "asyncio.ensure_future"];
const SPAWN_METHODS: &[&str] = &["create_task", "start_soon"];

pub struct Limiters {
    named: FxHashSet<(usize, String)>,
    attributes: FxHashSet<String>,
    bindings: Bindings,
}

#[inline]
fn last_segment(parsed: &ParsedFile, node: Node<'_>) -> String {
    parsed.node_text(node).rsplit('.').next().unwrap_or("").to_string()
}

pub fn limiters_of(parsed: &ParsedFile, bindings: &Bindings) -> Limiters {
    let root = parsed.root();
    let mut named: FxHashSet<(usize, String)> = FxHashSet::default();
    let mut attributes: FxHashSet<String> = FxHashSet::default();
    for assignment in parsed.nodes_of(&[ASSIGNMENT_KIND]) {
        let Some(target) = assignment.child_by_field_name("left") else {
            continue;
        };
        let Some(value) = assignment.child_by_field_name("right") else {
            continue;
        };
        if value.kind() != "call" {
            continue;
        }
        let callee = callee_of(&parsed.text, value);
        let is_factory = common::qualified(&callee, bindings)
            .is_some_and(|qualified| LIMITER_FACTORIES.contains(&qualified.as_str()));
        if !is_factory {
            continue;
        }
        let holder = ancestors(assignment)
            .into_iter()
            .find(|ancestor| matches!(ancestor.kind(), FUNCTION_KIND | CLASS_KIND));
        if target.kind() == "attribute"
            || (target.kind() == "identifier" && holder.is_some_and(|holder| holder.kind() == CLASS_KIND))
        {
            attributes.insert(last_segment(parsed, target));
        } else {
            let scope = enclosing_functions(assignment).into_iter().next();
            named.insert((
                scope.map_or_else(|| root.id(), |scope| scope.id()),
                parsed.node_text(target).to_string(),
            ));
        }
    }
    Limiters {
        named,
        attributes,
        bindings: bindings.clone(),
    }
}

fn is_limiter(parsed: &ParsedFile, reference: Node<'_>, limiters: &Limiters) -> bool {
    if reference.kind() == "attribute" {
        return limiters.attributes.contains(&last_segment(parsed, reference));
    }
    if reference.kind() != "identifier" {
        return false;
    }
    let text = parsed.node_text(reference);
    let mut scopes = enclosing_functions(reference);
    scopes.push(module_root(reference));
    scopes
        .into_iter()
        .any(|scope| limiters.named.contains(&(scope.id(), text.to_string())))
}

fn entered_values(statement: Node<'_>) -> Vec<Node<'_>> {
    let mut values = Vec::new();
    for item in subtree_nodes(statement) {
        if item.kind() != "with_item" {
            continue;
        }
        let Some(value) = item.child_by_field_name("value") else {
            continue;
        };
        if value.kind() == "as_pattern" {
            if let Some(first) = named_children(value).first().copied() {
                values.push(first);
            }
        } else {
            values.push(value);
        }
    }
    values
}

fn acquired_value<'a>(parsed: &ParsedFile, node: Node<'a>) -> Option<Node<'a>> {
    let awaited = if node.kind() == "await" {
        named_children(node).first().copied()
    } else {
        None
    };
    let function = awaited
        .filter(|awaited| awaited.kind() == "call")
        .and_then(|awaited| awaited.child_by_field_name("function"))?;
    if function.kind() != "attribute" || !ACQUIRING_METHODS.contains(&last_segment(parsed, function).as_str()) {
        return None;
    }
    function.child_by_field_name("object")
}

fn held_references<'a>(parsed: &ParsedFile, body: Node<'a>) -> Vec<Node<'a>> {
    let mut references = Vec::new();
    for node in subtree_nodes(body) {
        if node.kind() == "with_statement" && is_async(node) {
            references.extend(entered_values(node));
        } else if let Some(reference) = acquired_value(parsed, node) {
            references.push(reference);
        }
    }
    references
}

fn passed_argument<'a>(
    parsed: &ParsedFile,
    definition: Node<'a>,
    call: Option<Node<'a>>,
    name: &str,
) -> Option<Node<'a>> {
    let arguments = call.and_then(|call| call.child_by_field_name("arguments"))?;
    let values = named_children(arguments);
    let receiver = receiver_name(&parsed.text, definition);
    let parameters: Vec<String> = parameter_names(&parsed.text, definition)
        .into_iter()
        .filter(|parameter| receiver.is_none_or(|receiver| parameter != receiver))
        .collect();
    let positional = positional_arguments(&values);
    let index = parameters
        .iter()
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
    for reference in held_references(parsed, body) {
        let name = parsed.node_text(reference);
        let passed = parameters
            .iter()
            .any(|parameter| parameter == name)
            .then(|| passed_argument(parsed, definition, call, name))
            .flatten();
        if is_limiter(parsed, reference, limiters) || passed.is_some_and(|passed| is_limiter(parsed, passed, limiters))
        {
            return true;
        }
    }
    false
}

pub fn holds_limiter(parsed: &ParsedFile, body: Node<'_>, limiters: &Limiters) -> bool {
    held_references(parsed, body)
        .into_iter()
        .any(|reference| is_limiter(parsed, reference, limiters))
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
        return defined_function(&parsed.text, holder, Some(&last_segment(parsed, reference)));
    }
    let name = parsed.node_text(reference);
    let mut scopes = enclosing_functions(site);
    scopes.push(module_root(site));
    scopes
        .into_iter()
        .find_map(|scope| defined_function(&parsed.text, scope, Some(name)))
}

pub fn is_bounded_work(parsed: &ParsedFile, element: Node<'_>, limiters: &Limiters) -> bool {
    let call = fanned_call(parsed, element, limiters);
    if call.kind() != "call" {
        let definition = coroutine_definition(parsed, call, element);
        return definition.is_some_and(|definition| acquires_limiter(parsed, definition, None, limiters));
    }
    let callee = callee_of(&parsed.text, call);
    if common::qualified(&callee, &limiters.bindings)
        .is_some_and(|qualified| POOLED_CALLS.contains(&qualified.as_str()))
    {
        return true;
    }
    let Some(function) = call.child_by_field_name("function") else {
        return false;
    };
    coroutine_definition(parsed, function, element)
        .is_some_and(|definition| acquires_limiter(parsed, definition, Some(call), limiters))
}
