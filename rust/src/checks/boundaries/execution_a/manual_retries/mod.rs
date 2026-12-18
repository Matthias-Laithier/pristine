use tree_sitter::Node;

use super::common::{self, Bindings};
use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::owned_nodes;
use crate::syntax::{FUNCTION_KINDS, Language, ParsedFile, line_of, named_children};
const CHECK_ID: &str = "SAFE-18";
const EXIT_KINDS: &[&str] = &["return_statement", "break_statement"];
const PYTHON_LOOPS: &[&str] = &["for_statement", "while_statement"];
const PYTHON_SCOPE_STOPS: &[&str] = &["function_definition", "lambda", "class_definition"];
const PYTHON_SLEEPS: &[&str] = &["time.sleep", "asyncio.sleep", "anyio.sleep", "trio.sleep"];
const PYTHON_SLEEP_ROOTS: &[&str] = &["time", "asyncio", "anyio", "trio"];
const PYTHON_FIX: &str = "use tenacity (@retry(...) / AsyncRetrying) instead of manual try/except sleep loops";
const SCRIPT_LOOPS: &[&str] = &["for_statement", "for_in_statement", "while_statement", "do_statement"];
const SCRIPT_CLASS_KINDS: &[&str] = &[
    "generator_function",
    "class_declaration",
    "abstract_class_declaration",
    "class",
];
const SCRIPT_SLEEPS: &[&str] = &["setTimeout", "globalThis.setTimeout", "window.setTimeout"];
const SCRIPT_FIX: &str =
    "use a dedicated retry utility with bounded attempts, backoff, and jitter instead of manual catch/setTimeout loops";
pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "Hand-Rolled Retry Loops",
    summary: concat!(
        "Manual retry loops combining for/while, try/except (or try/catch), and sleep/setTimeout backoff ",
        "(either sleeping in the catch/except clause or returning/breaking on try success). Python code should ",
        "use tenacity (@retry / AsyncRetrying); JS/TS should use a bounded retry helper. Tests are exempt."
    ),
    languages: CheckLanguages::All,
    run: check_manual_retries,
};

fn try_exits_on_success(try_node: Node<'_>, stops: &[&str]) -> bool {
    try_node.child_by_field_name("body").is_some_and(|body| {
        owned_nodes(body, stops)
            .iter()
            .any(|node| EXIT_KINDS.contains(&node.kind()))
    })
}

fn is_python_sleep(parsed: &ParsedFile, node: Node<'_>, bindings: &Bindings) -> bool {
    node.kind() == "call"
        && common::qualified(&common::callee(parsed, node), bindings)
            .is_some_and(|qualified| PYTHON_SLEEPS.contains(&qualified.as_str()))
}

fn try_is_python_retry(try_node: Node<'_>, loop_has_sleep: bool, parsed: &ParsedFile, bindings: &Bindings) -> bool {
    let excepts: Vec<Node<'_>> = named_children(try_node)
        .into_iter()
        .filter(|child| child.kind() == "except_clause")
        .collect();
    if excepts.is_empty() {
        return false;
    }
    excepts.into_iter().any(|clause| {
        owned_nodes(clause, PYTHON_SCOPE_STOPS)
            .into_iter()
            .any(|node| is_python_sleep(parsed, node, bindings))
    }) || (loop_has_sleep && try_exits_on_success(try_node, PYTHON_SCOPE_STOPS))
}

fn is_python_retry_loop(loop_node: Node<'_>, parsed: &ParsedFile, bindings: &Bindings) -> bool {
    let mut stops: Vec<&str> = PYTHON_SCOPE_STOPS.to_vec();
    stops.extend(PYTHON_LOOPS);
    let owned = owned_nodes(loop_node, &stops);
    let tries: Vec<Node<'_>> = owned
        .iter()
        .copied()
        .filter(|node| node.kind() == "try_statement")
        .collect();
    if tries.is_empty() {
        return false;
    }
    let loop_has_sleep = owned.iter().any(|node| is_python_sleep(parsed, *node, bindings));
    tries
        .into_iter()
        .any(|try_node| try_is_python_retry(try_node, loop_has_sleep, parsed, bindings))
}

fn retry_finding(parsed: &ParsedFile, loop_node: Node<'_>, fix: &str) -> Finding {
    common::check_finding!(
        parsed,
        line_of(loop_node),
        Severity::Error,
        format!("hand-rolled retry loop; {fix}"),
    )
}

fn python_retries(parsed: &ParsedFile) -> Vec<Finding> {
    let bindings = common::python_bindings(parsed);
    if !bindings
        .values()
        .any(|target| PYTHON_SLEEP_ROOTS.contains(&target.split('.').next().unwrap_or("")))
    {
        return Vec::new();
    }
    parsed
        .nodes_of(PYTHON_LOOPS)
        .into_iter()
        .filter(|loop_node| is_python_retry_loop(*loop_node, parsed, &bindings))
        .map(|loop_node| retry_finding(parsed, loop_node, PYTHON_FIX))
        .collect()
}

fn is_promise_executor(parsed: &ParsedFile, node: Node<'_>) -> bool {
    matches!(node.kind(), "arrow_function" | "function_expression")
        && node
            .parent()
            .filter(|parent| parent.kind() == "arguments")
            .and_then(|parent| parent.parent())
            .is_some_and(|new_expression| {
                new_expression.kind() == "new_expression"
                    && common::text(parsed, new_expression.child_by_field_name("constructor")) == "Promise"
            })
}

fn has_script_sleep(parsed: &ParsedFile, root: Node<'_>, stops: &[&str]) -> bool {
    let mut pending: Vec<_> = named_children(root).into_iter().rev().collect();
    while let Some(current) = pending.pop() {
        if stops.contains(&current.kind()) && !is_promise_executor(parsed, current) {
            continue;
        }
        if current.kind() == "call_expression" && SCRIPT_SLEEPS.contains(&common::callee(parsed, current).as_ref()) {
            return true;
        }
        pending.extend(named_children(current).into_iter().rev());
    }
    false
}

fn try_is_script_retry(try_node: Node<'_>, loop_has_sleep: bool, parsed: &ParsedFile, stops: &[&str]) -> bool {
    let catches: Vec<Node<'_>> = named_children(try_node)
        .into_iter()
        .filter(|child| child.kind() == "catch_clause")
        .collect();
    if catches.is_empty() {
        return false;
    }
    catches
        .into_iter()
        .any(|clause| has_script_sleep(parsed, clause, stops))
        || (loop_has_sleep && try_exits_on_success(try_node, stops))
}

fn is_script_retry_loop(loop_node: Node<'_>, parsed: &ParsedFile, stops: &[&str]) -> bool {
    let mut loop_stops: Vec<&str> = stops.to_vec();
    loop_stops.extend(SCRIPT_LOOPS);
    let tries: Vec<Node<'_>> = owned_nodes(loop_node, &loop_stops)
        .into_iter()
        .filter(|node| node.kind() == "try_statement")
        .collect();
    if tries.is_empty() {
        return false;
    }
    let loop_has_sleep = has_script_sleep(parsed, loop_node, &loop_stops);
    tries
        .into_iter()
        .any(|try_node| try_is_script_retry(try_node, loop_has_sleep, parsed, stops))
}

fn script_retries(parsed: &ParsedFile) -> Vec<Finding> {
    let mut stops: Vec<&'static str> = FUNCTION_KINDS.to_vec();
    stops.extend(SCRIPT_CLASS_KINDS);
    parsed
        .nodes_of(SCRIPT_LOOPS)
        .into_iter()
        .filter(|loop_node| is_script_retry_loop(*loop_node, parsed, &stops))
        .map(|loop_node| retry_finding(parsed, loop_node, SCRIPT_FIX))
        .collect()
}

fn may_retry_manually(parsed: &ParsedFile) -> bool {
    if parsed.is_test {
        return false;
    }
    match parsed.language {
        Language::Python => {
            parsed.text.contains("sleep") && parsed.text.contains("except") && parsed.has_kind("try_statement")
        }
        language if language.is_script() => {
            parsed.text.contains("setTimeout") && parsed.text.contains("catch") && parsed.has_kind("try_statement")
        }
        _ => false,
    }
}

pub fn check_manual_retries(parsed: &ParsedFile) -> Vec<Finding> {
    if !may_retry_manually(parsed) {
        return Vec::new();
    }
    match parsed.language {
        Language::Python => python_retries(parsed),
        language if language.is_script() => script_retries(parsed),
        _ => Vec::new(),
    }
}
