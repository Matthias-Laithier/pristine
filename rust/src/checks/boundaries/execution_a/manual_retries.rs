//! SAFE-18: hand-rolled retry loops.

use tree_sitter::Node;

use super::common::{self, Bindings, compact};
use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::owned_nodes;
use crate::syntax::{FUNCTION_KINDS, Language, ParsedFile, line_of, named_children};

const CHECK_ID: &str = "SAFE-18";
const PYTHON_LOOPS: &[&str] = &["for_statement", "while_statement"];
const SCRIPT_LOOPS: &[&str] = &["for_statement", "for_in_statement", "while_statement", "do_statement"];
const PYTHON_SCOPE_STOPS: &[&str] = &["function_definition", "lambda", "class_definition"];
const SCRIPT_CLASS_KINDS: &[&str] = &[
    "generator_function",
    "class_declaration",
    "abstract_class_declaration",
    "class",
];
const PYTHON_SLEEPS: &[&str] = &["time.sleep", "asyncio.sleep", "anyio.sleep", "trio.sleep"];
const PYTHON_SLEEP_ROOTS: &[&str] = &["time", "asyncio", "anyio", "trio"];
const SCRIPT_SLEEPS: &[&str] = &["setTimeout", "globalThis.setTimeout", "window.setTimeout"];
const EXIT_KINDS: &[&str] = &["return_statement", "break_statement"];
const PYTHON_FIX: &str = "use tenacity (@retry(...) / AsyncRetrying) instead of manual try/except sleep loops";
const SCRIPT_FIX: &str =
    "use a dedicated retry utility with bounded attempts, backoff, and jitter instead of manual catch/setTimeout loops";

fn script_scope_stops() -> Vec<&'static str> {
    let mut stops: Vec<&'static str> = FUNCTION_KINDS.to_vec();
    stops.extend(SCRIPT_CLASS_KINDS);
    stops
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

fn is_promise_executor(parsed: &ParsedFile, node: Node<'_>) -> bool {
    if !matches!(node.kind(), "arrow_function" | "function_expression") {
        return false;
    }
    let Some(arguments) = node.parent() else {
        return false;
    };
    if arguments.kind() != "arguments" {
        return false;
    }
    let Some(new_expression) = arguments.parent() else {
        return false;
    };
    new_expression.kind() == "new_expression"
        && common::text(parsed, new_expression.child_by_field_name("constructor")) == "Promise"
}

fn has_python_sleep(parsed: &ParsedFile, root: Node<'_>, bindings: &Bindings, stops: &[&str]) -> bool {
    owned_nodes(root, stops).into_iter().any(|node| {
        node.kind() == "call"
            && common::qualified(&compact(parsed, node.child_by_field_name("function")), bindings)
                .is_some_and(|qualified| PYTHON_SLEEPS.contains(&qualified.as_str()))
    })
}

fn has_script_sleep(parsed: &ParsedFile, root: Node<'_>, stops: &[&str]) -> bool {
    let mut pending = named_children(root);
    pending.reverse();
    while let Some(current) = pending.pop() {
        if stops.contains(&current.kind()) && !is_promise_executor(parsed, current) {
            continue;
        }
        if current.kind() == "call_expression" && SCRIPT_SLEEPS.contains(&common::callee(parsed, current).as_ref()) {
            return true;
        }
        let mut children = named_children(current);
        children.reverse();
        pending.extend(children);
    }
    false
}

fn try_exits_on_success(try_node: Node<'_>, stops: &[&str]) -> bool {
    let Some(body) = try_node.child_by_field_name("body") else {
        return false;
    };
    owned_nodes(body, stops)
        .into_iter()
        .any(|node| EXIT_KINDS.contains(&node.kind()))
}

fn try_is_python_retry(try_node: Node<'_>, loop_has_sleep: bool, parsed: &ParsedFile, bindings: &Bindings) -> bool {
    let excepts: Vec<Node<'_>> = named_children(try_node)
        .into_iter()
        .filter(|child| child.kind() == "except_clause")
        .collect();
    if excepts.is_empty() {
        return false;
    }
    excepts
        .into_iter()
        .any(|clause| has_python_sleep(parsed, clause, bindings, PYTHON_SCOPE_STOPS))
        || (loop_has_sleep && try_exits_on_success(try_node, PYTHON_SCOPE_STOPS))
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
    let loop_has_sleep = owned.iter().any(|node| {
        node.kind() == "call"
            && common::qualified(&compact(parsed, node.child_by_field_name("function")), bindings)
                .is_some_and(|qualified| PYTHON_SLEEPS.contains(&qualified.as_str()))
    });
    tries
        .into_iter()
        .any(|try_node| try_is_python_retry(try_node, loop_has_sleep, parsed, bindings))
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
        .map(|loop_node| {
            common::finding(
                parsed,
                CHECK_ID,
                line_of(loop_node),
                Severity::Error,
                format!("hand-rolled retry loop; {PYTHON_FIX}"),
            )
        })
        .collect()
}

fn script_retries(parsed: &ParsedFile) -> Vec<Finding> {
    let stops = script_scope_stops();
    parsed
        .nodes_of(SCRIPT_LOOPS)
        .into_iter()
        .filter(|loop_node| is_script_retry_loop(*loop_node, parsed, &stops))
        .map(|loop_node| {
            common::finding(
                parsed,
                CHECK_ID,
                line_of(loop_node),
                Severity::Error,
                format!("hand-rolled retry loop; {SCRIPT_FIX}"),
            )
        })
        .collect()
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

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "Hand-Rolled Retry Loops",
    summary: "Manual retry loops combining for/while, try/except (or try/catch), and sleep/setTimeout backoff (either sleeping in the catch/except clause or returning/breaking on try success). Python code should use tenacity (@retry / AsyncRetrying); JS/TS should use a bounded retry helper. Tests are exempt.",
    languages: CheckLanguages::All,
    run: check_manual_retries,
};

#[cfg(test)]
mod tests {
    use super::*;

    fn findings(path: &str, language: Language, source: &str) -> Vec<Finding> {
        check_manual_retries(&common::parse(path, language, source))
    }

    #[test]
    fn flags_python_manual_retry_loops() {
        let source = "import time\ndef fetch_with_retry(action) -> object:\n    for attempt in range(3):\n        try:\n            return action()\n        except RuntimeError:\n            time.sleep(attempt + 1)\n    raise RuntimeError('failed')\n";
        let found = findings("retry.py", Language::Python, source);
        assert_eq!(
            found
                .iter()
                .map(|finding| (finding.line, finding.severity))
                .collect::<Vec<_>>(),
            [(3, Severity::Error)]
        );
        assert!(found[0].message.contains("tenacity"));
    }

    #[test]
    fn flags_typescript_manual_retry_loops() {
        let source = "export async function fetchWithRetry(action: () => Promise<string>): Promise<string> {\n  for (let attempt = 0; attempt < 3; attempt += 1) {\n    try {\n      return await action();\n    } catch {\n      await new Promise((resolve) => setTimeout(resolve, 100));\n    }\n  }\n  throw new Error('failed');\n}\n";
        assert_eq!(
            findings("retry.ts", Language::TypeScript, source)
                .iter()
                .map(|finding| finding.line)
                .collect::<Vec<_>>(),
            [2]
        );
    }

    #[test]
    fn allows_plain_sleep_loops_and_daemon_polling() {
        let poll = "import time\ndef poll_until_ready(check) -> bool:\n    for _ in range(3):\n        if check():\n            return True\n        time.sleep(1)\n    return False\n";
        assert!(findings("poll.py", Language::Python, poll).is_empty());
        let worker = "import asyncio\nasync def worker_loop(shutdown, process_job, log_error) -> None:\n    while not shutdown.is_set():\n        try:\n            await process_job()\n        except RuntimeError as error:\n            log_error(error)\n        await asyncio.sleep(5)\n";
        assert!(findings("worker.py", Language::Python, worker).is_empty());
    }

    #[test]
    fn catches_for_of_retries_and_ignores_nested_callbacks() {
        let source = "export async function retryForOf(delays: number[], action: () => Promise<string>): Promise<string> {\n  for (const ms of delays) {\n    try {\n      return await action();\n    } catch {\n      await new Promise((resolve) => setTimeout(resolve, ms));\n    }\n  }\n  throw new Error('failed');\n}\nexport function notRetry(items: string[], onClick: (fn: () => void) => void): void {\n  for (const item of items) {\n    try {\n      onClick(() => { return; });\n    } catch {\n      onClick(() => { setTimeout(() => {}, 10); });\n    }\n  }\n}\n";
        assert_eq!(
            findings("retry_of.ts", Language::TypeScript, source)
                .iter()
                .map(|finding| finding.line)
                .collect::<Vec<_>>(),
            [2]
        );
    }

    #[test]
    fn python_retries_stop_at_nested_function_boundaries() {
        let source = "import time\ndef not_retry(items: list[str], register) -> None:\n    for item in items:\n        try:\n            def helper() -> int:\n                return 1\n            register(helper)\n        except RuntimeError:\n            def later() -> None:\n                time.sleep(1)\n            register(later)\n";
        assert!(findings("nested.py", Language::Python, source).is_empty());
    }

    #[test]
    fn tests_are_exempt() {
        let source = "import time\ndef test_retry() -> object:\n    for attempt in range(3):\n        try:\n            return action()\n        except RuntimeError:\n            time.sleep(attempt)\n";
        assert!(findings("tests/test_retry.py", Language::Python, source).is_empty());
    }
}
