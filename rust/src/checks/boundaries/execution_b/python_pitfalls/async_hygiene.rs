use tree_sitter::Node;

use super::super::common::{Bindings, base_name, error, expression_head, qualified_call, tail, warning};
use crate::reports::findings::Finding;
use crate::syntax::parsing::{is_async, is_docstring, line_of, owned_nodes};
use crate::syntax::python_scopes::ancestors;
use crate::syntax::{NESTED_SCOPE_KINDS, ParsedFile, named_children};

const CHECK_ID: &str = "SAFE-40";
const EXEMPT_DECORATORS: &[&str] = &["abstractmethod", "overload", "override"];
const EXEMPT_ATTR_DECORATORS: &[&str] = &["exception_handler", "middleware", "defn", "run"];
const ASYNC_DUNDERS: &[&str] = &["__aenter__", "__aexit__", "__aiter__", "__anext__"];
const ENTRYPOINT_DIRS: &[&str] = &["cli", "scripts", "migrations", "alembic"];
const MAIN_STRINGS: &[&str] = &["\"__main__\"", "'__main__'"];
const RUN_IN_ASYNC: &str =
    "calling 'asyncio.run()' inside an async function raises RuntimeError; await the coroutine directly";
const RUN_IN_LIBRARY: &str = "'asyncio.run()' in a library module fails under an active event loop; keep event loop entrypoints in CLI or __main__ modules";
const GET_EVENT_LOOP: &str =
    "'asyncio.get_event_loop()' is deprecated without a running loop; use 'asyncio.get_running_loop()'";

fn exempt_decorator(parsed: &ParsedFile, decorator: Node<'_>) -> bool {
    let Some(expression) = decorator.named_child(0).filter(|_| decorator.kind() == "decorator") else {
        return false;
    };
    let raw = expression_head(parsed, expression);
    let name = tail(raw.as_ref());
    EXEMPT_DECORATORS.contains(&name)
        || (raw.as_ref().rsplit_once('.').is_some_and(|(head, _)| !head.is_empty())
            && EXEMPT_ATTR_DECORATORS.contains(&name))
}

fn has_exempt_decorator(parsed: &ParsedFile, function: Node<'_>) -> bool {
    let Some(parent) = function
        .parent()
        .filter(|parent| parent.kind() == "decorated_definition")
    else {
        return false;
    };
    named_children(parent)
        .into_iter()
        .any(|child| exempt_decorator(parsed, child))
}

fn in_exempt_class(parsed: &ParsedFile, function: Node<'_>) -> bool {
    let definition = function
        .parent()
        .filter(|parent| parent.kind() == "decorated_definition")
        .unwrap_or(function);
    let Some(owner) = definition
        .parent()
        .filter(|parent| parent.kind() == "block")
        .and_then(|body| body.parent())
        .filter(|owner| owner.kind() == "class_definition")
    else {
        return false;
    };
    let Some(bases) = owner.child_by_field_name("superclasses") else {
        return false;
    };
    named_children(bases)
        .into_iter()
        .any(|child| child.kind() != "keyword_argument" && base_name(parsed, child) != "object")
}

fn is_stub_statement(parsed: &ParsedFile, statement: Node<'_>) -> bool {
    let single = statement.named_child_count() == 1;
    let ellipsis = single && statement.named_child(0).is_some_and(|child| child.kind() == "ellipsis");
    let not_implemented = single
        && statement
            .named_child(0)
            .is_some_and(|raised| tail(expression_head(parsed, raised).as_ref()) == "NotImplementedError");
    match statement.kind() {
        "pass_statement" => true,
        "expression_statement" => ellipsis,
        "raise_statement" => not_implemented,
        _ => false,
    }
}

fn is_stub_body(parsed: &ParsedFile, body: Node<'_>) -> bool {
    named_children(body)
        .into_iter()
        .filter(|child| {
            let docstring = is_docstring(*child)
                || (child.kind() == "expression_statement"
                    && child.named_child_count() == 1
                    && child.named_child(0).is_some_and(is_docstring));
            child.kind() != "comment" && !docstring
        })
        .all(|statement| is_stub_statement(parsed, statement))
}

fn is_async_operation(node: Node<'_>) -> bool {
    matches!(node.kind(), "await" | "yield")
        || is_async(node)
        || (node.kind() == "for_in_clause"
            && node.child_count() > 0
            && node.child(0).is_some_and(|child| child.kind() == "async"))
}

pub(super) fn cargo_cult_async_findings(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.is_test || !parsed.text.contains("async") {
        return Vec::new();
    }
    parsed
        .nodes_of(&["function_definition"])
        .into_iter()
        .filter_map(|function| {
            let body = function.child_by_field_name("body")?;
            let cargo_cult = is_async(function)
                && !ASYNC_DUNDERS.contains(&parsed.function_name(function))
                && !has_exempt_decorator(parsed, function)
                && !in_exempt_class(parsed, function)
                && !is_stub_body(parsed, body)
                && !owned_nodes(body, NESTED_SCOPE_KINDS)
                    .into_iter()
                    .any(is_async_operation);
            cargo_cult.then(|| {
                let name = parsed.function_name(function);
                let message = format!(
                    "async function '{name}' contains no await, async for, async with, or yield; define it as a regular function"
                );
                warning(parsed, CHECK_ID, line_of(function), message)
            })
        })
        .collect()
}

fn is_main_guard(parsed: &ParsedFile, statement: Node<'_>) -> bool {
    let Some(condition) = statement.child_by_field_name("condition") else {
        return false;
    };
    if condition.kind() != "comparison_operator" {
        return false;
    }
    let mut has_name = false;
    let mut has_main = false;
    for part in named_children(condition)
        .into_iter()
        .map(|child| parsed.node_text(child))
    {
        has_name |= part == "__name__";
        has_main |= MAIN_STRINGS.contains(&part);
    }
    has_name && has_main
}

fn is_entrypoint_module(parsed: &ParsedFile) -> bool {
    let path = parsed.pure_path();
    path.file_name().and_then(|name| name.to_str()) == Some("__main__.py")
        || parsed.text.starts_with("#!")
        || path.parent().is_some_and(|parent| {
            parent.components().any(|part| {
                let name = part.as_os_str().to_string_lossy().to_lowercase();
                ENTRYPOINT_DIRS.contains(&name.as_str())
            })
        })
}

fn in_main_guard(parsed: &ParsedFile, node: Node<'_>) -> bool {
    ancestors(node)
        .into_iter()
        .any(|holder| holder.kind() == "if_statement" && is_main_guard(parsed, holder))
}

fn asyncio_run_finding(parsed: &ParsedFile, call: Node<'_>, entrypoint: bool) -> Option<Finding> {
    let enclosing = ancestors(call)
        .into_iter()
        .find(|holder| holder.kind() == "function_definition");
    if enclosing.is_some_and(is_async) {
        return Some(error(parsed, CHECK_ID, line_of(call), RUN_IN_ASYNC));
    }
    if parsed.is_test || entrypoint || in_main_guard(parsed, call) {
        return None;
    }
    Some(warning(parsed, CHECK_ID, line_of(call), RUN_IN_LIBRARY))
}

pub(super) fn asyncio_call_findings(parsed: &ParsedFile, bindings: &Bindings) -> Vec<Finding> {
    if !bindings
        .values()
        .any(|target| target.split('.').next() == Some("asyncio"))
    {
        return Vec::new();
    }
    let entrypoint = is_entrypoint_module(parsed);
    let mut findings = Vec::new();
    for call in parsed.nodes_of(&["call"]) {
        let Some(qualified) = qualified_call(parsed, call, bindings) else {
            continue;
        };
        if qualified == "asyncio.run" {
            findings.extend(asyncio_run_finding(parsed, call, entrypoint));
        } else if qualified == "asyncio.get_event_loop" && !parsed.is_test {
            findings.push(error(parsed, CHECK_ID, line_of(call), GET_EVENT_LOOP));
        }
    }
    findings
}
