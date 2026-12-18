use rustc_hash::FxHashMap;
use tree_sitter::Node;

use super::super::common::{
    Bindings, call_arguments, callee_of, error, keyword_values, positional_arguments, qualified_call, qualified_callee,
    tail, warning,
};
use crate::reports::findings::Finding;
use crate::syntax::ParsedFile;
use crate::syntax::calls::has_unknown_argument;
use crate::syntax::parsing::{line_of, owned_nodes};
use crate::syntax::python_scopes::ancestors;

const CHECK_ID: &str = "SAFE-40";
const ALEMBIC_NULLABLE_MSG: &str = "op.add_column(..., nullable=False) without server_default= fails on non-empty tables; add server_default= or migrate in two steps";
const RETURN_MSG: &str =
    "'return' inside a finally block silently swallows active exceptions; move control flow outside finally";
const SUBPROCESS_CHECK_MSG: &str = "discarded subprocess.run() without check=True silently ignores non-zero exit codes; pass check=True or inspect result.returncode";
const POPEN_WAIT_MSG: &str =
    "Popen.wait() with stdout=PIPE or stderr=PIPE can deadlock when buffers fill; use communicate()";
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

type PipeVariables = FxHashMap<(usize, String), Vec<&'static str>>;

pub(super) fn runtime_footgun_findings(parsed: &ParsedFile, bindings: &Bindings) -> Vec<Finding> {
    if parsed.is_test {
        return Vec::new();
    }
    let mut findings = subprocess_findings(parsed, bindings);
    if parsed.text.contains("finally") {
        for clause in parsed.nodes_of(&["finally_clause"]) {
            findings.extend(clause_findings(parsed, clause));
        }
    }
    findings.extend(module_level_asyncio_findings(parsed, bindings));
    findings.extend(alembic_add_column_findings(parsed));
    findings
}

fn owner_function<'tree>(parsed: &'tree ParsedFile, node: Node<'tree>) -> Node<'tree> {
    ancestors(node)
        .into_iter()
        .find(|ancestor| ancestor.kind() == "function_definition")
        .unwrap_or_else(|| parsed.root())
}

fn pipe_streams(parsed: &ParsedFile, call: Node<'_>, arguments: &[Node<'_>]) -> Option<(String, Vec<&'static str>)> {
    let keywords = keyword_values(parsed, arguments);
    let streams: Vec<_> = ["stdout", "stderr"]
        .into_iter()
        .filter(|stream| {
            keywords
                .get(stream)
                .is_some_and(|value| tail(parsed.node_text(*value)) == "PIPE")
        })
        .collect();
    let parent = call.parent().filter(|parent| parent.kind() == "assignment")?;
    let target = parent.child_by_field_name("left").map(|node| parsed.node_text(node))?;
    (!streams.is_empty() && !target.is_empty()).then(|| (target.to_string(), streams))
}

fn undrained_wait_finding(parsed: &ParsedFile, call: Node<'_>, pipes: &PipeVariables) -> Option<Finding> {
    let callee = callee_of(parsed, call);
    let variable = callee.strip_suffix(".wait")?;
    let owner = owner_function(parsed, call);
    let streams = pipes.get(&(owner.id(), variable.to_string()))?;
    let text = parsed.node_text(owner);
    if text.contains(variable)
        && streams
            .iter()
            .all(|stream| text.contains(&format!("{variable}.{stream}")))
    {
        return None;
    }
    Some(error(parsed, CHECK_ID, line_of(call), POPEN_WAIT_MSG))
}

fn run_finding(parsed: &ParsedFile, call: Node<'_>, arguments: &[Node<'_>]) -> Option<Finding> {
    let discarded = call
        .parent()
        .is_some_and(|parent| matches!(parent.kind(), "expression_statement" | "block" | "module"));
    if !discarded || has_unknown_argument(arguments) || keyword_values(parsed, arguments).contains_key("check") {
        return None;
    }
    Some(warning(parsed, CHECK_ID, line_of(call), SUBPROCESS_CHECK_MSG))
}

fn record_pipe(parsed: &ParsedFile, call: Node<'_>, arguments: &[Node<'_>], pipes: &mut PipeVariables) {
    if let Some((target, streams)) = pipe_streams(parsed, call, arguments) {
        pipes.insert((owner_function(parsed, call).id(), target), streams);
    }
}

fn subprocess_findings(parsed: &ParsedFile, bindings: &Bindings) -> Vec<Finding> {
    if !parsed.text.contains("subprocess") && !parsed.text.contains("Popen") {
        return Vec::new();
    }
    let calls = parsed.nodes_of(&["call"]);
    let mut findings = Vec::new();
    let mut pipes: PipeVariables = FxHashMap::default();
    for &call in &calls {
        let raw = callee_of(parsed, call);
        let qualified = qualified_callee(raw.as_ref(), bindings).unwrap_or_else(|| raw.into_owned());
        let arguments = call_arguments(call);
        if qualified == "subprocess.run" {
            findings.extend(run_finding(parsed, call, &arguments));
        } else if qualified == "subprocess.Popen" {
            record_pipe(parsed, call, &arguments, &mut pipes);
        }
    }
    findings.extend(
        calls
            .iter()
            .filter_map(|&call| undrained_wait_finding(parsed, call, &pipes)),
    );
    findings
}

fn clause_findings(parsed: &ParsedFile, clause: Node<'_>) -> Vec<Finding> {
    let mut findings: Vec<Finding> = owned_nodes(clause, FINALLY_RETURN_BREAK)
        .into_iter()
        .filter(|node| node.kind() == "return_statement")
        .map(|node| error(parsed, CHECK_ID, line_of(node), RETURN_MSG))
        .collect();
    for node in owned_nodes(clause, FINALLY_SCOPE_BREAK)
        .into_iter()
        .filter(|node| matches!(node.kind(), "break_statement" | "continue_statement"))
    {
        let keyword = node.kind().strip_suffix("_statement").unwrap_or(node.kind());
        let message = format!(
            "'{keyword}' inside a finally block silently swallows active exceptions; move control flow outside finally"
        );
        findings.push(error(parsed, CHECK_ID, line_of(node), message));
    }
    findings
}

fn module_level_asyncio_findings(parsed: &ParsedFile, bindings: &Bindings) -> Vec<Finding> {
    if !parsed.text.contains("asyncio") && !bindings.values().any(|value| value.starts_with("asyncio.")) {
        return Vec::new();
    }
    parsed
        .nodes_of(&["call"])
        .into_iter()
        .filter_map(|call| {
            let qualified = qualified_call(parsed, call, bindings)?;
            let nested = ancestors(call)
                .into_iter()
                .any(|ancestor| matches!(ancestor.kind(), "function_definition" | "lambda"));
            (ASYNCIO_SYNC_PRIMITIVES.contains(&qualified.as_str()) && !nested).then(|| {
                let message = format!("module/class-level '{qualified}()' is created outside an active event loop; construct it inside an async function or lifespan");
                error(parsed, CHECK_ID, line_of(call), message)
            })
        })
        .collect()
}

fn added_column<'tree>(parsed: &ParsedFile, call: Node<'tree>) -> Option<Node<'tree>> {
    let arguments = call_arguments(call);
    let positional = positional_arguments(&arguments);
    let column = if positional.len() >= 2 {
        positional.get(1).copied()
    } else {
        keyword_values(parsed, &arguments).get("column").copied()
    }?;
    (column.kind() == "call" && tail(callee_of(parsed, column).as_ref()) == "Column").then_some(column)
}

fn alembic_add_column_findings(parsed: &ParsedFile) -> Vec<Finding> {
    if !parsed.text.contains("add_column") || !parsed.text.contains("nullable") {
        return Vec::new();
    }
    parsed
        .nodes_of(&["call"])
        .into_iter()
        .filter(|call| callee_of(parsed, *call) == "op.add_column")
        .filter_map(|call| added_column(parsed, call).map(|column| (call, column)))
        .filter(|(_, column)| {
            let keywords = keyword_values(parsed, &call_arguments(*column));
            keywords.get("nullable").is_some_and(|value| value.kind() == "false")
                && !keywords.contains_key("server_default")
        })
        .map(|(call, _)| warning(parsed, CHECK_ID, line_of(call), ALEMBIC_NULLABLE_MSG))
        .collect()
}
