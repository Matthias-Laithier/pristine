use rustc_hash::FxHashMap;
use tree_sitter::Node;

use super::super::common::{
    Bindings, arguments, callee_of, finding, keyword_values, positional_arguments, qualified_call, qualified_or_raw,
    tail,
};
use super::CHECK_ID;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::ParsedFile;
use crate::syntax::calls::has_unknown_argument;
use crate::syntax::parsing::{line_of, owned_nodes};
use crate::syntax::python_scopes::ancestors;

const ASYNCIO_SYNC_PRIMITIVES: &[&str] = &[
    "asyncio.Lock",
    "asyncio.Semaphore",
    "asyncio.BoundedSemaphore",
    "asyncio.Event",
    "asyncio.Condition",
];
const FINALLY_SCOPE_BREAK: &[&str] = &[
    "function_definition",
    "class_definition",
    "lambda",
    "for_statement",
    "while_statement",
];
const FINALLY_RETURN_BREAK: &[&str] = &["function_definition", "class_definition", "lambda"];
const SUBPROCESS_CHECK_MSG: &str = "discarded subprocess.run() without check=True silently ignores non-zero exit codes; pass check=True or inspect result.returncode";
const POPEN_WAIT_MSG: &str =
    "Popen.wait() with stdout=PIPE or stderr=PIPE can deadlock when buffers fill; use communicate()";
const ALEMBIC_NULLABLE_MSG: &str = "op.add_column(..., nullable=False) without server_default= fails on non-empty tables; add server_default= or migrate in two steps";

fn call_arguments(call: Node<'_>) -> Vec<Node<'_>> {
    arguments(call)
        .into_iter()
        .filter(|child| child.kind() != "comment")
        .collect()
}

fn is_discarded_run(call: Node<'_>) -> bool {
    call.parent()
        .is_some_and(|parent| matches!(parent.kind(), "expression_statement" | "block" | "module"))
}

fn owner_function_id(node: Node<'_>) -> usize {
    ancestors(node)
        .into_iter()
        .find(|ancestor| ancestor.kind() == "function_definition")
        .map(|ancestor| ancestor.id())
        .unwrap_or(0)
}

fn popen_pipe_target(
    parsed: &ParsedFile,
    call: Node<'_>,
    arguments: &[Node<'_>],
) -> Option<(usize, String, Vec<&'static str>)> {
    let keywords = keyword_values(parsed, arguments);
    let streams: Vec<_> = ["stdout", "stderr"]
        .into_iter()
        .filter(|stream| {
            keywords
                .get(stream)
                .is_some_and(|value| tail(parsed.node_text(*value)) == "PIPE")
        })
        .collect();
    let parent = call.parent()?;
    if streams.is_empty() || parent.kind() != "assignment" {
        return None;
    }
    let target = parent
        .child_by_field_name("left")
        .map(|node| parsed.node_text(node))
        .unwrap_or("");
    if target.is_empty() {
        return None;
    }
    Some((owner_function_id(call), target.to_string(), streams))
}

fn owner_node_for_id<'tree>(parsed: &'tree ParsedFile, owner_id: usize) -> Node<'tree> {
    if owner_id == 0 {
        return parsed.root();
    }
    parsed
        .nodes_of(&["function_definition"])
        .into_iter()
        .find(|function| function.id() == owner_id)
        .unwrap_or_else(|| parsed.root())
}

fn streams_drained(parsed: &ParsedFile, owner_id: usize, variable: &str, streams: &[&str]) -> bool {
    let text = parsed.node_text(owner_node_for_id(parsed, owner_id));
    streams
        .iter()
        .all(|stream| text.contains(&format!("{variable}.{stream}")))
}

fn subprocess_findings(parsed: &ParsedFile, bindings: &Bindings) -> Vec<Finding> {
    let mut findings = Vec::new();
    if !parsed.text.contains("subprocess") && !parsed.text.contains("Popen") {
        return findings;
    }
    let mut pipe_variables: FxHashMap<(usize, String), Vec<&'static str>> = FxHashMap::default();
    let calls = parsed.nodes_of(&["call"]);
    for &call in &calls {
        let qualified = qualified_or_raw(parsed, call, bindings);
        let arguments = call_arguments(call);
        if qualified == "subprocess.run"
            && is_discarded_run(call)
            && !has_unknown_argument(&arguments)
            && !keyword_values(parsed, &arguments).contains_key("check")
        {
            findings.push(finding(
                parsed,
                CHECK_ID,
                line_of(call),
                Severity::Warning,
                SUBPROCESS_CHECK_MSG,
            ));
        } else if qualified == "subprocess.Popen"
            && let Some((owner, target, streams)) = popen_pipe_target(parsed, call, &arguments)
        {
            pipe_variables.insert((owner, target), streams);
        }
    }
    if pipe_variables.is_empty() {
        return findings;
    }
    for call in calls {
        let callee = callee_of(parsed, call);
        let Some(variable) = callee.strip_suffix(".wait") else {
            continue;
        };
        let key = (owner_function_id(call), variable.to_string());
        if let Some(streams) = pipe_variables.get(&key)
            && !streams_drained(parsed, key.0, &key.1, streams)
        {
            findings.push(finding(
                parsed,
                CHECK_ID,
                line_of(call),
                Severity::Error,
                POPEN_WAIT_MSG,
            ));
        }
    }
    findings
}

fn clause_escape_findings(parsed: &ParsedFile, clause: Node<'_>) -> Vec<Finding> {
    let mut findings = Vec::new();
    for node in owned_nodes(clause, FINALLY_RETURN_BREAK) {
        if node.kind() == "return_statement" {
            findings.push(finding(
                parsed,
                CHECK_ID,
                line_of(node),
                Severity::Error,
                "'return' inside a finally block silently swallows active exceptions; move control flow outside finally",
            ));
        }
    }
    for node in owned_nodes(clause, FINALLY_SCOPE_BREAK) {
        if matches!(node.kind(), "break_statement" | "continue_statement") {
            let keyword = node.kind().strip_suffix("_statement").unwrap_or(node.kind());
            findings.push(finding(
                parsed,
                CHECK_ID,
                line_of(node),
                Severity::Error,
                format!("'{keyword}' inside a finally block silently swallows active exceptions; move control flow outside finally"),
            ));
        }
    }
    findings
}

fn finally_findings(parsed: &ParsedFile) -> Vec<Finding> {
    let mut findings = Vec::new();
    if !parsed.text.contains("finally") {
        return findings;
    }
    for clause in parsed.nodes_of(&["finally_clause"]) {
        findings.extend(clause_escape_findings(parsed, clause));
    }
    findings
}

fn inside_function_or_lambda(node: Node<'_>) -> bool {
    ancestors(node)
        .into_iter()
        .any(|ancestor| matches!(ancestor.kind(), "function_definition" | "lambda"))
}

fn module_level_asyncio_findings(parsed: &ParsedFile, bindings: &Bindings) -> Vec<Finding> {
    let mut findings = Vec::new();
    if !parsed.text.contains("asyncio") && !bindings.values().any(|value| value.starts_with("asyncio.")) {
        return findings;
    }
    for call in parsed.nodes_of(&["call"]) {
        let Some(qualified) = qualified_call(parsed, call, bindings) else {
            continue;
        };
        if ASYNCIO_SYNC_PRIMITIVES.contains(&qualified.as_str()) && !inside_function_or_lambda(call) {
            findings.push(finding(
                parsed,
                CHECK_ID,
                line_of(call),
                Severity::Error,
                format!("module/class-level '{qualified}()' is created outside an active event loop; construct it inside an async function or lifespan"),
            ));
        }
    }
    findings
}

fn alembic_add_column_findings(parsed: &ParsedFile) -> Vec<Finding> {
    let mut findings = Vec::new();
    if !parsed.text.contains("add_column") || !parsed.text.contains("nullable") {
        return findings;
    }
    for call in parsed.nodes_of(&["call"]) {
        if callee_of(parsed, call) != "op.add_column" {
            continue;
        }
        let arguments = call_arguments(call);
        let positional = positional_arguments(&arguments);
        let keywords = keyword_values(parsed, &arguments);
        let column = if positional.len() >= 2 {
            positional.get(1).copied()
        } else {
            keywords.get("column").copied()
        };
        let Some(column) = column else {
            continue;
        };
        if column.kind() != "call" || tail(callee_of(parsed, column).as_ref()) != "Column" {
            continue;
        }
        let column_arguments = call_arguments(column);
        let column_keywords = keyword_values(parsed, &column_arguments);
        if column_keywords
            .get("nullable")
            .is_some_and(|value| value.kind() == "false")
            && !column_keywords.contains_key("server_default")
        {
            findings.push(finding(
                parsed,
                CHECK_ID,
                line_of(call),
                Severity::Warning,
                ALEMBIC_NULLABLE_MSG,
            ));
        }
    }
    findings
}

pub(super) fn runtime_footgun_findings(parsed: &ParsedFile, bindings: &Bindings) -> Vec<Finding> {
    if parsed.is_test {
        return Vec::new();
    }
    let mut findings = subprocess_findings(parsed, bindings);
    findings.extend(finally_findings(parsed));
    findings.extend(module_level_asyncio_findings(parsed, bindings));
    findings.extend(alembic_add_column_findings(parsed));
    findings
}
