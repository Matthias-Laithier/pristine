//! Script fan-out over collections of awaited imported loads.

use rustc_hash::FxHashSet;
use tree_sitter::Node;

use super::common::{self, enclosing_function};
use crate::clients::script_calls::{ScriptScopes, qualified_script_call, script_bindings};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::{owned_nodes, subtree_nodes};
use crate::syntax::{FUNCTION_KINDS, ParsedFile, line_of, named_children};

const SIZE_KEYS: &[&str] = &["limit", "size", "pageSize", "take", "maxResults", "count"];
const WORKFLOW_PREFIXES: &[&str] = &["@temporalio/", "@mistralai/workflows/"];
const PROMISE_ALL: &str = "Promise.all";

fn imported_load(
    parsed: &ParsedFile,
    value: Option<Node<'_>>,
    bindings: &rustc_hash::FxHashMap<String, String>,
    scopes: &mut ScriptScopes,
) -> bool {
    let Some(value) = value else {
        return false;
    };
    if value.kind() != "await_expression" {
        return false;
    }
    let Some(call) = named_children(value).first().copied() else {
        return false;
    };
    if call.kind() != "call_expression" || qualified_script_call(parsed, call, bindings, scopes).is_none() {
        return false;
    }
    let keys: FxHashSet<&str> = subtree_nodes(call)
        .into_iter()
        .filter(|node| node.kind() == "pair")
        .map(|node| common::text(parsed, node.child_by_field_name("key")))
        .collect();
    let has_number = call.child_by_field_name("arguments").is_some_and(|arguments| {
        named_children(arguments)
            .iter()
            .any(|argument| argument.kind() == "number")
    });
    !has_number && keys.iter().all(|key| !SIZE_KEYS.contains(key))
}

fn loaded_collection(
    parsed: &ParsedFile,
    mapped: Node<'_>,
    name: &str,
    bindings: &rustc_hash::FxHashMap<String, String>,
    scopes: &mut ScriptScopes,
) -> bool {
    let Some(scope) = enclosing_function(mapped) else {
        return false;
    };
    if scope.child_by_field_name("parameters").is_some_and(|params| {
        subtree_nodes(params)
            .into_iter()
            .any(|node| parsed.node_text(node) == name)
    }) {
        return false;
    }
    let body = scope.child_by_field_name("body").unwrap_or(scope);
    let mut assignments: Vec<Node<'_>> = Vec::new();
    for node in std::iter::once(body).chain(owned_nodes(body, FUNCTION_KINDS)) {
        if !matches!(node.kind(), "variable_declarator" | "assignment_expression") {
            continue;
        }
        let target = node
            .child_by_field_name("name")
            .or_else(|| node.child_by_field_name("left"));
        if target.is_some_and(|target| parsed.node_text(target) == name) {
            assignments.push(node);
        }
    }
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
    if !FUNCTION_KINDS.contains(&callback.kind())
        || !(0..callback.child_count()).any(|index| callback.child(index).is_some_and(|child| child.kind() == "async"))
    {
        return None;
    }
    let body = callback.child_by_field_name("body")?;
    let awaited = body.kind() == "await_expression"
        || owned_nodes(body, FUNCTION_KINDS)
            .iter()
            .any(|node| node.kind() == "await_expression");
    awaited.then(|| (mapped, parsed.node_text(receiver).to_string()))
}

fn callback_uses_limiter(
    parsed: &ParsedFile,
    mapped: Node<'_>,
    bindings: &rustc_hash::FxHashMap<String, String>,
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
    let mut limiters: FxHashSet<String> = FxHashSet::default();
    for node in parsed.nodes_of(&["variable_declarator"]) {
        let Some(value) = node.child_by_field_name("value") else {
            continue;
        };
        if value.kind() != "call_expression" {
            continue;
        }
        let callee = common::callee(parsed, value);
        if factories.contains(callee.as_ref()) && !scopes.is_shadowed(parsed, value, callee.as_ref(), false) {
            if let Some(name) = node.child_by_field_name("name") {
                limiters.insert(parsed.node_text(name).to_string());
            }
        }
    }
    let Some(callback) = mapped
        .child_by_field_name("arguments")
        .and_then(|arguments| named_children(arguments).first().copied())
    else {
        return false;
    };
    subtree_nodes(callback)
        .into_iter()
        .any(|node| node.kind() == "call_expression" && limiters.contains(common::callee(parsed, node).as_ref()))
}

pub fn script_fan_out(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.is_test {
        return Vec::new();
    }
    let bindings = script_bindings(parsed);
    if bindings.is_empty()
        || bindings
            .values()
            .any(|target| WORKFLOW_PREFIXES.iter().any(|prefix| target.starts_with(prefix)))
    {
        return Vec::new();
    }
    let mut scopes = ScriptScopes::new();
    let mut findings = Vec::new();
    for call in parsed.nodes_of(&["call_expression"]) {
        let callee = common::callee(parsed, call);
        if callee != PROMISE_ALL {
            continue;
        }
        let Some(arguments) = call.child_by_field_name("arguments") else {
            continue;
        };
        let Some((mapped, name)) = fanned_map(parsed, &named_children(arguments)) else {
            continue;
        };
        if scopes.is_shadowed(parsed, call, "Promise", false)
            || !loaded_collection(parsed, mapped, &name, &bindings, &mut scopes)
            || callback_uses_limiter(parsed, mapped, &bindings, &mut scopes)
        {
            continue;
        }
        findings.push(common::finding(
            parsed,
            super::CHECK_ID,
            line_of(call),
            Severity::Warning,
            format!("'{callee}' fans out over '{name}' with no concurrency bound; use a bounded concurrency limiter"),
        ));
    }
    findings
}
