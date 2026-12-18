use rustc_hash::FxHashSet;
use tree_sitter::Node;

use super::support::{finding, unwrap_expression};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::calls::callee_of;
use crate::syntax::parsing::owned_nodes;
use crate::syntax::{FUNCTION_KINDS, ParsedFile};

const WAITFOR_EVENT_MESSAGE: &str =
    "do not fire user/DOM events inside waitFor(); waitFor retries and re-triggers side effects";
const USER_EVENT_METHODS: &[&str] = &[
    "click",
    "dblClick",
    "tripleClick",
    "type",
    "clear",
    "selectOptions",
    "deselectOptions",
    "upload",
    "hover",
    "unhover",
    "keyboard",
    "pointer",
    "tab",
    "paste",
    "copy",
    "cut",
];

fn user_event_bindings(parsed: &ParsedFile) -> FxHashSet<&str> {
    let mut names = FxHashSet::default();
    if !parsed.text.contains("userEvent") || !parsed.text.contains("setup") {
        return names;
    }
    for node in parsed.nodes_of(&["variable_declarator", "assignment_expression"]) {
        let declaration = node.kind() == "variable_declarator";
        let target = node.child_by_field_name(if declaration { "name" } else { "left" });
        let Some(target) = target.filter(|target| target.kind() == "identifier") else {
            continue;
        };
        let value = unwrap_expression(node.child_by_field_name(if declaration { "value" } else { "right" }));
        let setup = value.is_some_and(|value| {
            value.kind() == "call_expression" && callee_of(&parsed.text, value) == "userEvent.setup"
        });
        if setup {
            names.insert(parsed.node_text(target));
        }
    }
    names
}

fn is_event_side_effect(parsed: &ParsedFile, call: Node<'_>, user_variables: &FxHashSet<&str>) -> bool {
    let callee = callee_of(&parsed.text, call);
    if callee == "fireEvent" || callee.starts_with("fireEvent.") || callee.starts_with("userEvent.") {
        return true;
    }
    if user_variables.is_empty() {
        return false;
    }
    let Some(function) = call.child_by_field_name("function") else {
        return false;
    };
    if function.kind() != "member_expression" {
        return false;
    }
    let Some(object) = unwrap_expression(function.child_by_field_name("object")) else {
        return false;
    };
    object.kind() == "identifier"
        && user_variables.contains(parsed.node_text(object))
        && parsed
            .text_of(function.child_by_field_name("property"))
            .is_some_and(|property| USER_EVENT_METHODS.contains(&property))
}

fn waitfor_body<'a>(parsed: &ParsedFile, call: Node<'a>) -> Option<Node<'a>> {
    let callee = callee_of(&parsed.text, call);
    if callee != "waitFor" && !callee.ends_with(".waitFor") {
        return None;
    }
    let arguments = call.child_by_field_name("arguments")?;
    let first = unwrap_expression(arguments.named_child(0))?;
    if !matches!(first.kind(), "arrow_function" | "function_expression") {
        return None;
    }
    let body = first.child_by_field_name("body")?;
    (!FUNCTION_KINDS.contains(&body.kind())).then_some(body)
}

fn callback_events(
    parsed: &ParsedFile,
    body: Node<'_>,
    user_variables: &FxHashSet<&str>,
    seen: &mut FxHashSet<usize>,
    findings: &mut Vec<Finding>,
) {
    for inner in std::iter::once(body).chain(owned_nodes(body, FUNCTION_KINDS)) {
        if inner.kind() != "call_expression" || seen.contains(&inner.start_byte()) {
            continue;
        }
        if is_event_side_effect(parsed, inner, user_variables) {
            seen.insert(inner.start_byte());
            findings.push(finding(parsed, inner, Severity::Error, WAITFOR_EVENT_MESSAGE));
        }
    }
}

pub(super) fn waitfor_side_effect_findings(parsed: &ParsedFile, findings: &mut Vec<Finding>) {
    if !parsed.text.contains("waitFor") || (!parsed.text.contains("fireEvent") && !parsed.text.contains("userEvent")) {
        return;
    }
    let user_variables = user_event_bindings(parsed);
    let mut seen = FxHashSet::default();
    for call in parsed.nodes_of(&["call_expression"]) {
        let Some(body) = waitfor_body(parsed, call) else {
            continue;
        };
        callback_events(parsed, body, &user_variables, &mut seen, findings);
    }
}
