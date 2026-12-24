use tree_sitter::Node;

use super::super::common::{Bindings, error, qualified_call, warning};
use crate::reports::findings::Finding;
use crate::syntax::parsing::{is_async, line_of};
use crate::syntax::python_scopes::ancestors;
use crate::syntax::{ParsedFile, named_children};

const CHECK_ID: &str = "SAFE-40";
const ENTRYPOINT_DIRS: &[&str] = &["cli", "scripts", "migrations", "alembic"];
const MAIN_STRINGS: &[&str] = &["\"__main__\"", "'__main__'"];
const RUN_IN_ASYNC: &str =
    "calling 'asyncio.run()' inside an async function raises RuntimeError; await the coroutine directly";
const RUN_IN_LIBRARY: &str = "'asyncio.run()' in a library module fails under an active event loop; keep event loop entrypoints in CLI or __main__ modules";
const GET_EVENT_LOOP: &str =
    "'asyncio.get_event_loop()' is deprecated without a running loop; use 'asyncio.get_running_loop()'";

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

pub(in super::super) fn asyncio_call_findings(
    parsed: &ParsedFile,
    bindings: &Bindings,
    calls: &[Node<'_>],
) -> Vec<Finding> {
    if (!parsed.text.contains("run") && !parsed.text.contains("get_event_loop"))
        || !bindings
            .values()
            .any(|target| target.split('.').next() == Some("asyncio"))
    {
        return Vec::new();
    }
    let entrypoint = is_entrypoint_module(parsed);
    let mut findings = Vec::new();
    for &call in calls {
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
