use rustc_hash::FxHashSet;
use tree_sitter::Node;

use super::super::common::{self, Bindings, enclosing_function, text};
use super::{CHECK_ID, PROMISE_ALL, SCRIPT_FIX, SIZE_KEYS, WORKFLOW_PREFIXES};
use crate::clients::script_calls::{ScriptScopes, qualified_script_call, script_bindings};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::{owned_nodes, subtree_nodes};
use crate::syntax::{FUNCTION_KINDS, ParsedFile, line_of, named_children};

fn imported_load(parsed: &ParsedFile, value: Option<Node<'_>>, bindings: &Bindings, scopes: &mut ScriptScopes) -> bool {
    let Some(call) = value
        .filter(|value| value.kind() == "await_expression")
        .and_then(|value| named_children(value).first().copied())
    else {
        return false;
    };
    if call.kind() != "call_expression" || qualified_script_call(parsed, call, bindings, scopes).is_none() {
        return false;
    }
    let keys: FxHashSet<&str> = subtree_nodes(call)
        .into_iter()
        .filter(|node| node.kind() == "pair")
        .map(|node| text(parsed, node.child_by_field_name("key")))
        .collect();
    let has_number = call.child_by_field_name("arguments").is_some_and(|arguments| {
        named_children(arguments)
            .iter()
            .any(|argument| argument.kind() == "number")
    });
    !has_number && keys.iter().all(|key| !SIZE_KEYS.contains(key))
}

fn assignments<'a>(parsed: &ParsedFile, body: Node<'a>, name: &str) -> Vec<Node<'a>> {
    std::iter::once(body)
        .chain(owned_nodes(body, FUNCTION_KINDS))
        .filter(|node| matches!(node.kind(), "variable_declarator" | "assignment_expression"))
        .filter(|node| {
            let target = node
                .child_by_field_name("name")
                .or_else(|| node.child_by_field_name("left"));
            target.is_some_and(|target| parsed.node_text(target) == name)
        })
        .collect()
}

fn is_parameter(parsed: &ParsedFile, scope: Node<'_>, name: &str) -> bool {
    scope.child_by_field_name("parameters").is_some_and(|params| {
        subtree_nodes(params)
            .into_iter()
            .any(|node| parsed.node_text(node) == name)
    })
}

fn loaded_collection(
    parsed: &ParsedFile,
    mapped: Node<'_>,
    name: &str,
    bindings: &Bindings,
    scopes: &mut ScriptScopes,
) -> bool {
    let Some(scope) = enclosing_function(mapped) else {
        return false;
    };
    if is_parameter(parsed, scope, name) {
        return false;
    }
    let body = scope.child_by_field_name("body").unwrap_or(scope);
    let assignments = assignments(parsed, body, name);
    !assignments.is_empty()
        && assignments
            .iter()
            .any(|assignment| assignment.start_byte() < mapped.start_byte())
        && assignments.iter().all(|assignment| {
            imported_load(
                parsed,
                assignment
                    .child_by_field_name("value")
                    .or_else(|| assignment.child_by_field_name("right")),
                bindings,
                scopes,
            )
        })
}

fn fanned_map<'a>(parsed: &ParsedFile, arguments: &[Node<'a>]) -> Option<(Node<'a>, String)> {
    if arguments.len() != 1 || arguments[0].kind() != "call_expression" {
        return None;
    }
    let mapped = arguments[0];
    let member = mapped.child_by_field_name("function")?;
    let receiver = member.child_by_field_name("object")?;
    if receiver.kind() != "identifier" || parsed.text_of(member.child_by_field_name("property")) != Some("map") {
        return None;
    }
    let callbacks = mapped.child_by_field_name("arguments")?;
    let callback = named_children(callbacks).first().copied()?;
    if !FUNCTION_KINDS.contains(&callback.kind()) || !common::async_token(callback) {
        return None;
    }
    let body = callback.child_by_field_name("body")?;
    let awaited = body.kind() == "await_expression"
        || owned_nodes(body, FUNCTION_KINDS)
            .iter()
            .any(|node| node.kind() == "await_expression");
    awaited.then(|| (mapped, parsed.node_text(receiver).to_string()))
}

fn limiter_names(parsed: &ParsedFile, factories: &FxHashSet<&str>, scopes: &mut ScriptScopes) -> FxHashSet<String> {
    parsed
        .nodes_of(&["variable_declarator"])
        .into_iter()
        .filter_map(|node| {
            let value = node
                .child_by_field_name("value")
                .filter(|value| value.kind() == "call_expression")?;
            let callee = common::callee(parsed, value);
            let name = node.child_by_field_name("name")?;
            (factories.contains(callee.as_ref()) && !scopes.is_shadowed(parsed, value, callee.as_ref(), false))
                .then(|| parsed.node_text(name).to_string())
        })
        .collect()
}

fn callback_uses_limiter(
    parsed: &ParsedFile,
    mapped: Node<'_>,
    bindings: &Bindings,
    scopes: &mut ScriptScopes,
) -> bool {
    let factories: FxHashSet<&str> = bindings
        .iter()
        .filter(|(_, target)| target.as_str() == "p-limit/default")
        .map(|(name, _)| name.as_str())
        .collect();
    if factories.is_empty() {
        return false;
    }
    let limiters = limiter_names(parsed, &factories, scopes);
    mapped
        .child_by_field_name("arguments")
        .and_then(|arguments| named_children(arguments).first().copied())
        .is_some_and(|callback| {
            subtree_nodes(callback).into_iter().any(|node| {
                node.kind() == "call_expression" && limiters.contains(common::callee(parsed, node).as_ref())
            })
        })
}

fn script_finding(
    parsed: &ParsedFile,
    call: Node<'_>,
    bindings: &Bindings,
    scopes: &mut ScriptScopes,
) -> Option<Finding> {
    let callee = common::callee(parsed, call);
    if callee != PROMISE_ALL {
        return None;
    }
    let arguments = call.child_by_field_name("arguments")?;
    let (mapped, name) = fanned_map(parsed, &named_children(arguments))?;
    if scopes.is_shadowed(parsed, call, "Promise", false)
        || !loaded_collection(parsed, mapped, &name, bindings, scopes)
        || callback_uses_limiter(parsed, mapped, bindings, scopes)
    {
        return None;
    }
    Some(common::check_finding!(
        parsed,
        line_of(call),
        Severity::Warning,
        format!("'{callee}' fans out over '{name}' with no concurrency bound; {SCRIPT_FIX}"),
    ))
}

pub fn script_fan_out(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.is_test {
        return Vec::new();
    }
    let bindings = script_bindings(parsed);
    let durable = bindings
        .values()
        .any(|target| WORKFLOW_PREFIXES.iter().any(|prefix| target.starts_with(prefix)));
    if bindings.is_empty() || durable {
        return Vec::new();
    }
    let mut scopes = ScriptScopes::new();
    parsed
        .nodes_of(&["call_expression"])
        .into_iter()
        .filter_map(|call| script_finding(parsed, call, &bindings, &mut scopes))
        .collect()
}
