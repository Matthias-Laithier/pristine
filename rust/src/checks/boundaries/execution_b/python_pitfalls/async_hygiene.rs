use tree_sitter::Node;

use super::super::common::{Bindings, callee_of, children, finding, first_named, qualified_call, tail};
use super::CHECK_ID;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::{is_async, is_docstring, line_of, owned_nodes};
use crate::syntax::python_scopes::ancestors;
use crate::syntax::{NESTED_SCOPE_KINDS, ParsedFile};

const EXEMPT_DECORATORS: &[&str] = &["abstractmethod", "overload", "override"];
const EXEMPT_ATTR_DECORATORS: &[&str] = &["exception_handler", "middleware", "defn", "run"];
const ASYNC_DUNDERS: &[&str] = &["__aenter__", "__aexit__", "__aiter__", "__anext__"];
const ENTRYPOINT_DIRS: &[&str] = &["cli", "scripts", "migrations", "alembic"];
const MAIN_STRINGS: &[&str] = &["\"__main__\"", "'__main__'"];

fn is_exempt_decorator(parsed: &ParsedFile, decorator: Node<'_>) -> bool {
    let Some(expression) = first_named(decorator) else {
        return false;
    };
    let raw = if expression.kind() == "call" {
        callee_of(parsed, expression)
    } else {
        parsed.node_text(expression).into()
    };
    let (head, has_dot, tail) =
        raw.rsplit_once('.')
            .map(|(head, tail)| (head, true, tail))
            .unwrap_or(("", false, raw.as_ref()));
    EXEMPT_DECORATORS.contains(&tail) || (has_dot && !head.is_empty() && EXEMPT_ATTR_DECORATORS.contains(&tail))
}

fn has_exempt_decorator(parsed: &ParsedFile, function: Node<'_>) -> bool {
    function.parent().is_some_and(|parent| {
        parent.kind() == "decorated_definition"
            && children(parent)
                .into_iter()
                .any(|child| child.kind() == "decorator" && is_exempt_decorator(parsed, child))
    })
}

fn base_tail<'text>(parsed: &'text ParsedFile, node: Node<'_>) -> &'text str {
    let target = if node.kind() == "subscript" {
        node.child_by_field_name("value").unwrap_or(node)
    } else {
        node
    };
    tail(parsed.node_text(target))
}

fn in_exempt_class(parsed: &ParsedFile, function: Node<'_>) -> bool {
    let definition = function
        .parent()
        .filter(|parent| parent.kind() == "decorated_definition")
        .unwrap_or(function);
    let Some(body) = definition.parent() else {
        return false;
    };
    if body.kind() != "block" {
        return false;
    }
    let Some(owner) = body.parent() else {
        return false;
    };
    if owner.kind() != "class_definition" {
        return false;
    }
    owner.child_by_field_name("superclasses").is_some_and(|bases| {
        children(bases)
            .into_iter()
            .any(|child| child.kind() != "keyword_argument" && base_tail(parsed, child) != "object")
    })
}

fn is_stub_statement(parsed: &ParsedFile, statement: Node<'_>) -> bool {
    if statement.kind() == "pass_statement" {
        return true;
    }
    if statement.kind() == "expression_statement" && statement.named_child_count() == 1 {
        return statement.named_child(0).is_some_and(|child| child.kind() == "ellipsis");
    }
    if statement.kind() != "raise_statement" || statement.named_child_count() != 1 {
        return false;
    }
    let Some(raised) = statement.named_child(0) else {
        return false;
    };
    let head = if raised.kind() == "call" {
        callee_of(parsed, raised)
    } else {
        parsed.node_text(raised).into()
    };
    tail(head.as_ref()) == "NotImplementedError"
}

fn is_docstring_statement(statement: Node<'_>) -> bool {
    is_docstring(statement)
        || (statement.kind() == "expression_statement"
            && statement.named_child_count() == 1
            && statement.named_child(0).is_some_and(is_docstring))
}

fn is_stub_body(parsed: &ParsedFile, body: Node<'_>) -> bool {
    let statements: Vec<_> = children(body)
        .into_iter()
        .filter(|child| child.kind() != "comment" && !is_docstring_statement(*child))
        .collect();
    statements.is_empty()
        || statements
            .into_iter()
            .all(|statement| is_stub_statement(parsed, statement))
}

fn is_async_operation(node: Node<'_>) -> bool {
    matches!(node.kind(), "await" | "yield")
        || is_async(node)
        || (node.kind() == "for_in_clause"
            && node.child_count() > 0
            && node.child(0).is_some_and(|child| child.kind() == "async"))
}

fn has_async_operation(body: Node<'_>) -> bool {
    owned_nodes(body, NESTED_SCOPE_KINDS)
        .into_iter()
        .any(is_async_operation)
}

fn enclosing_function(node: Node<'_>) -> Option<Node<'_>> {
    ancestors(node)
        .into_iter()
        .find(|holder| holder.kind() == "function_definition")
}

fn is_main_guard(parsed: &ParsedFile, statement: Node<'_>) -> bool {
    let Some(condition) = statement.child_by_field_name("condition") else {
        return false;
    };
    if condition.kind() != "comparison_operator" {
        return false;
    }
    let parts: Vec<_> = children(condition)
        .into_iter()
        .map(|child| parsed.node_text(child))
        .collect();
    parts.contains(&"__name__") && parts.iter().any(|part| MAIN_STRINGS.contains(part))
}

fn is_entrypoint_module(parsed: &ParsedFile) -> bool {
    if parsed.pure_path().file_name().and_then(|name| name.to_str()) == Some("__main__.py")
        || parsed.text.starts_with("#!")
    {
        return true;
    }
    let parts: Vec<_> = parsed.pure_path().components().collect();
    parts.iter().take(parts.len().saturating_sub(1)).any(|part| {
        let name = part.as_os_str().to_string_lossy().to_lowercase();
        ENTRYPOINT_DIRS.contains(&name.as_str())
    })
}

fn in_main_guard(parsed: &ParsedFile, node: Node<'_>) -> bool {
    ancestors(node)
        .into_iter()
        .any(|holder| holder.kind() == "if_statement" && is_main_guard(parsed, holder))
}

fn cargo_cult_async_findings(parsed: &ParsedFile) -> Vec<Finding> {
    let mut findings = Vec::new();
    if parsed.is_test {
        return findings;
    }
    for function in parsed.nodes_of(&["function_definition"]) {
        let Some(body) = function.child_by_field_name("body") else {
            continue;
        };
        let name = parsed.function_name(function);
        if !is_async(function)
            || ASYNC_DUNDERS.contains(&name)
            || has_exempt_decorator(parsed, function)
            || in_exempt_class(parsed, function)
            || is_stub_body(parsed, body)
            || has_async_operation(body)
        {
            continue;
        }
        findings.push(finding(
            parsed,
            CHECK_ID,
            line_of(function),
            Severity::Warning,
            format!("async function '{name}' contains no await, async for, async with, or yield; define it as a regular function"),
        ));
    }
    findings
}

fn asyncio_run_finding(parsed: &ParsedFile, call: Node<'_>, entrypoint: bool) -> Option<Finding> {
    if enclosing_function(call).is_some_and(is_async) {
        return Some(finding(
            parsed,
            CHECK_ID,
            line_of(call),
            Severity::Error,
            "calling 'asyncio.run()' inside an async function raises RuntimeError; await the coroutine directly",
        ));
    }
    if parsed.is_test || entrypoint || in_main_guard(parsed, call) {
        return None;
    }
    Some(finding(
        parsed,
        CHECK_ID,
        line_of(call),
        Severity::Warning,
        "'asyncio.run()' in a library module fails under an active event loop; keep event loop entrypoints in CLI or __main__ modules",
    ))
}

fn asyncio_call_findings(parsed: &ParsedFile, bindings: &Bindings) -> Vec<Finding> {
    let mut findings = Vec::new();
    if !bindings
        .values()
        .any(|target| target.split('.').next() == Some("asyncio"))
    {
        return findings;
    }
    let entrypoint = is_entrypoint_module(parsed);
    for call in parsed.nodes_of(&["call"]) {
        let Some(qualified) = qualified_call(parsed, call, bindings) else {
            continue;
        };
        if qualified == "asyncio.run" {
            if let Some(finding) = asyncio_run_finding(parsed, call, entrypoint) {
                findings.push(finding);
            }
        } else if qualified == "asyncio.get_event_loop" && !parsed.is_test {
            findings.push(finding(
                parsed,
                CHECK_ID,
                line_of(call),
                Severity::Error,
                "'asyncio.get_event_loop()' is deprecated without a running loop; use 'asyncio.get_running_loop()'",
            ));
        }
    }
    findings
}

pub(super) fn async_hygiene_findings(parsed: &ParsedFile, bindings: &Bindings) -> Vec<Finding> {
    let mut findings = cargo_cult_async_findings(parsed);
    findings.extend(asyncio_call_findings(parsed, bindings));
    findings
}
