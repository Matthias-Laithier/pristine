use rustc_hash::FxHashMap;
use tree_sitter::Node;

use super::super::common::{
    Bindings, call_arguments, callee_of, error, keyword_values, qualified_callee, tail, warning,
};
use crate::reports::findings::Finding;
use crate::syntax::ParsedFile;
use crate::syntax::calls::has_unknown_argument;
use crate::syntax::parsing::line_of;
use crate::syntax::python_scopes::ancestors;

const CHECK_ID: &str = "SAFE-40";
const SUBPROCESS_CHECK_MSG: &str = "discarded subprocess.run() without check=True silently ignores non-zero exit codes; pass check=True or inspect result.returncode";
const POPEN_WAIT_MSG: &str =
    "Popen.wait() with stdout=PIPE or stderr=PIPE can deadlock when buffers fill; use communicate()";

type PipeVariables = FxHashMap<(usize, String), Vec<&'static str>>;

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

pub(super) fn subprocess_findings(parsed: &ParsedFile, bindings: &Bindings) -> Vec<Finding> {
    if !parsed.text.contains("subprocess") && !parsed.text.contains("Popen") {
        return Vec::new();
    }
    let calls = parsed.nodes_of(&["call"]);
    let mut findings = Vec::new();
    let mut pipes: PipeVariables = FxHashMap::default();
    for &call in &calls {
        let raw = callee_of(parsed, call);
        let qualified = qualified_callee(raw.as_ref(), bindings).unwrap_or_else(|| raw.into_owned());
        if qualified == "subprocess.run" {
            let arguments = call_arguments(call);
            findings.extend(run_finding(parsed, call, &arguments));
        } else if qualified == "subprocess.Popen" {
            let arguments = call_arguments(call);
            record_pipe(parsed, call, &arguments, &mut pipes);
        }
    }
    if !pipes.is_empty() {
        findings.extend(
            calls
                .iter()
                .filter_map(|&call| undrained_wait_finding(parsed, call, &pipes)),
        );
    }
    findings
}
