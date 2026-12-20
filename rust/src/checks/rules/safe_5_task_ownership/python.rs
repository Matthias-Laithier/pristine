use std::collections::HashMap;
use std::sync::LazyLock;

use regex::Regex;
use tree_sitter::Node;

use super::CHECK_ID;
use crate::checks::boundaries::execution_a::common::{self, compact, first_child_if, text};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::is_async;
use crate::syntax::python_calls::qualified_callee;
use crate::syntax::python_scopes::{ancestors, own_nodes};
use crate::syntax::{NESTED_SCOPE_KINDS, ParsedFile, line_of, named_children};

type PythonBindings = HashMap<String, String>;

const TASK_FACTORIES: &[&str] = &["asyncio.create_task", "asyncio.ensure_future"];
const CANCELLED_ERRORS: &[&str] = &["asyncio.CancelledError", "asyncio.exceptions.CancelledError"];
const STR_CALLS: &[&str] = &["str", "repr", "type"];
static LOOP_RECEIVER: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"(?i)\A([\w.]*\.)?\w*loop(\(\))?\z").ok());

pub(super) fn dropped_task(parsed: &ParsedFile, call: Node<'_>, bindings: &PythonBindings) -> Option<Finding> {
    let parent = call.parent()?;
    let statement = if parent.kind() == "expression_statement" {
        parent.parent().unwrap_or(parent)
    } else {
        parent
    };
    if !matches!(statement.kind(), "module" | "block") {
        return None;
    }
    let callee = compact(parsed, call.child_by_field_name("function"));
    let (receiver, method) = callee.rsplit_once('.').unwrap_or(("", callee.as_str()));
    let is_spawn = (method == "create_task"
        && LOOP_RECEIVER.as_ref().is_some_and(|pattern| pattern.is_match(receiver)))
        || qualified_callee(&callee, bindings).is_some_and(|qualified| TASK_FACTORIES.contains(&qualified.as_str()));
    if !is_spawn {
        return None;
    }
    Some(common::check_finding!(
        parsed,
        line_of(call),
        Severity::Error,
        format!(
            "'{callee}(...)' creates a task and drops its reference; keep the task and await it, or spawn it in a TaskGroup"
        ),
    ))
}

fn caught_names(parsed: &ParsedFile, clause: Node<'_>) -> Vec<String> {
    let caught = clause.child_by_field_name("value");
    let caught = caught.map(|node| first_child_if(node, &["as_pattern"]));
    let Some(caught) = caught else {
        return Vec::new();
    };
    let nodes = if matches!(caught.kind(), "tuple" | "parenthesized_expression") {
        named_children(caught)
    } else {
        vec![caught]
    };
    nodes
        .into_iter()
        .map(|node| parsed.node_text(node).to_string())
        .collect()
}

fn can_be_cancelled(clause: Node<'_>) -> bool {
    let mut chain = Vec::new();
    for scope in ancestors(clause) {
        chain.push(scope);
        if NESTED_SCOPE_KINDS.contains(&scope.kind()) {
            break;
        }
    }
    let Some(last) = chain.last() else {
        return false;
    };
    if !is_async(*last)
        || chain
            .iter()
            .any(|scope| matches!(scope.kind(), "except_clause" | "finally_clause"))
    {
        return false;
    }
    let Some(body) = chain[0].child_by_field_name("body") else {
        return false;
    };
    own_nodes(body, NESTED_SCOPE_KINDS, None).into_iter().any(|node| {
        !NESTED_SCOPE_KINDS.contains(&node.kind())
            && (is_async(node)
                || (node.kind() == "await"
                    && node
                        .named_child(0)
                        .is_some_and(|child| !matches!(child.kind(), "identifier" | "attribute" | "subscript"))))
    })
}

fn names_include_cancellation(names: &[String], bindings: &PythonBindings) -> bool {
    names.iter().any(|name| {
        qualified_callee(name, bindings).is_some_and(|qualified| CANCELLED_ERRORS.contains(&qualified.as_str()))
    })
}

fn catches_cancellation(parsed: &ParsedFile, clause: Node<'_>, bindings: &PythonBindings) -> bool {
    let names = caught_names(parsed, clause);
    if names_include_cancellation(&names, bindings) {
        return can_be_cancelled(clause);
    }
    if (!names.is_empty() && !names.iter().any(|name| name == "BaseException")) || !can_be_cancelled(clause) {
        return false;
    }
    let Some(parent) = clause.parent() else {
        return true;
    };
    let siblings = named_children(parent);
    let position = siblings
        .iter()
        .position(|sibling| sibling.id() == clause.id())
        .unwrap_or(0);
    !siblings[..position]
        .iter()
        .any(|node| names_include_cancellation(&caught_names(parsed, *node), bindings))
}

fn uses_caught_value(parsed: &ParsedFile, reference: Node<'_>) -> bool {
    let Some(parent) = reference.parent() else {
        return false;
    };
    let Some(holder) = parent.parent() else {
        return false;
    };
    if parent.kind() == "interpolation" {
        return false;
    }
    if parent.kind() == "keyword_argument" {
        return parent.child_by_field_name("value") == Some(reference)
            && text(parsed, parent.child_by_field_name("name")) != "exc_info";
    }
    let holder_callee = compact(parsed, holder.child_by_field_name("function"));
    parent.kind() != "argument_list" || !STR_CALLS.contains(&holder_callee.as_str())
}

fn propagates(parsed: &ParsedFile, clause: Node<'_>) -> bool {
    let caught = clause.child_by_field_name("value");
    let alias = caught.and_then(|caught| caught.child_by_field_name("alias"));
    let Some(block) = named_children(clause).last().copied() else {
        return false;
    };
    let nodes = own_nodes(block, NESTED_SCOPE_KINDS, None);
    nodes
        .iter()
        .any(|node| !NESTED_SCOPE_KINDS.contains(&node.kind()) && node.kind() == "raise_statement")
        || nodes.iter().any(|node| {
            if NESTED_SCOPE_KINDS.contains(&node.kind()) || node.kind() != "identifier" {
                return false;
            }
            let value = parsed.node_text(*node);
            let matched = alias.is_some_and(|alias| parsed.node_text(alias) == value) || value == "add_note";
            matched && uses_caught_value(parsed, *node)
        })
}

pub(super) fn cancellation_finding(
    parsed: &ParsedFile,
    clause: Node<'_>,
    bindings: &PythonBindings,
) -> Option<Finding> {
    if !catches_cancellation(parsed, clause, bindings) || propagates(parsed, clause) {
        return None;
    }
    let head = common::exception_head(parsed, clause.child_by_field_name("value"));
    Some(common::check_finding!(
        parsed,
        line_of(clause),
        Severity::Error,
        format!("'{head}' swallows the task's cancellation; re-raise it with a bare 'raise' after the cleanup"),
    ))
}
