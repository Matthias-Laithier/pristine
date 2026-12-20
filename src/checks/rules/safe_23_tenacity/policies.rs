use tree_sitter::Node;

use crate::checks::boundaries::execution_b::common::{
    Bindings, Keywords, error, keyword_values, positional_arguments, qualified_call, qualified_callee, warning,
};
use crate::reports::findings::Finding;
use crate::syntax::parsing::{line_of, typed_subtree_nodes};
use crate::syntax::{ParsedFile, named_children};

pub(super) const STOP_FIX: &str =
    "pass an explicit stop= policy (such as stop_after_attempt(...) or stop_after_delay(...))";
pub(super) const WAIT_FIX: &str = "pass an explicit wait= backoff policy (such as wait_exponential_jitter(...))";
const CHECK_ID: &str = "SAFE-23";
const RETRY_EXC_CALLS: &[&str] = &[
    "tenacity.retry_if_exception_type",
    "tenacity.retry.retry_if_exception_type",
];
const STOP_NEVER: &[&str] = &["tenacity.stop_never", "tenacity.stop.stop_never"];
const WAIT_NONE: &[&str] = &["tenacity.wait_none", "tenacity.wait.wait_none"];
const BROAD_EXCEPTIONS: &[&str] = &[
    "Exception",
    "BaseException",
    "builtins.Exception",
    "builtins.BaseException",
];
const JITTERLESS_WAITS: &[&str] = &[
    "tenacity.wait_fixed",
    "tenacity.wait_exponential",
    "tenacity.wait.wait_fixed",
    "tenacity.wait.wait_exponential",
];
const JITTER_WAITS: &[&str] = &[
    "tenacity.wait_random",
    "tenacity.wait_exponential_jitter",
    "tenacity.wait_random_exponential",
    "tenacity.wait.wait_random",
    "tenacity.wait.wait_exponential_jitter",
    "tenacity.wait.wait_random_exponential",
];
const BROAD_RETRY_MSG: &str = "do not retry bare Exception/BaseException; narrow to transient network/timeout errors";
const JITTER_MSG: &str = "add jitter (wait_exponential_jitter or + wait_random) to avoid retry storms";

pub(super) fn explicit_arg_findings(
    parsed: &ParsedFile,
    call: Node<'_>,
    qualified: &str,
    keywords: &Keywords<'_, '_>,
    bindings: &Bindings,
) -> Vec<Finding> {
    let line = line_of(call);
    let mut findings = Vec::new();
    if keywords
        .get("retry")
        .is_some_and(|expr| has_broad_retry(parsed, *expr, bindings))
    {
        findings.push(error(parsed, CHECK_ID, line, BROAD_RETRY_MSG));
    }
    if keywords
        .get("stop")
        .is_some_and(|expr| is_stop_never(parsed, *expr, bindings))
    {
        let message = format!("'{qualified}()' uses 'stop=stop_never' and can retry forever; {STOP_FIX}");
        findings.push(error(parsed, CHECK_ID, line, message));
    }
    if let Some(&wait_expr) = keywords.get("wait") {
        findings.extend(wait_findings(parsed, line, qualified, wait_expr, bindings));
    }
    findings
}

fn wait_findings(
    parsed: &ParsedFile,
    line: usize,
    qualified: &str,
    wait_expr: Node<'_>,
    bindings: &Bindings,
) -> Vec<Finding> {
    if is_wait_none(parsed, wait_expr, bindings) {
        let message = format!("'{qualified}()' uses 'wait=wait_none()' with no backoff; {WAIT_FIX}");
        return vec![error(parsed, CHECK_ID, line, message)];
    }
    if !is_jitterless_wait(parsed, wait_expr, bindings) {
        return Vec::new();
    }
    vec![warning(parsed, CHECK_ID, line, JITTER_MSG)]
}

fn called_targets(parsed: &ParsedFile, expression: Node<'_>, bindings: &Bindings) -> Vec<Option<String>> {
    typed_subtree_nodes(expression, &["call"])
        .into_iter()
        .map(|call| qualified_call(parsed, call, bindings))
        .collect()
}

fn is_wait_none(parsed: &ParsedFile, wait_expr: Node<'_>, bindings: &Bindings) -> bool {
    let called = called_targets(parsed, wait_expr, bindings);
    if called.is_empty() {
        return qualified_callee(parsed.node_text(wait_expr), bindings)
            .is_some_and(|name| WAIT_NONE.contains(&name.as_str()));
    }
    called
        .into_iter()
        .all(|target| target.as_deref().is_some_and(|name| WAIT_NONE.contains(&name)))
}

fn target_matches(target: Option<&str>, names: &[&str]) -> bool {
    target.is_some_and(|name| names.contains(&name))
}

fn is_jitterless_wait(parsed: &ParsedFile, wait_expr: Node<'_>, bindings: &Bindings) -> bool {
    let called = called_targets(parsed, wait_expr, bindings);
    let any = |names: &[&str]| called.iter().any(|target| target_matches(target.as_deref(), names));
    any(JITTERLESS_WAITS) && !any(JITTER_WAITS)
}

fn has_broad_retry(parsed: &ParsedFile, retry_expr: Node<'_>, bindings: &Bindings) -> bool {
    typed_subtree_nodes(retry_expr, &["call"]).into_iter().any(|call| {
        qualified_call(parsed, call, bindings).is_some_and(|qualified| {
            RETRY_EXC_CALLS.contains(&qualified.as_str()) && call_retries_broad_exception(parsed, call)
        })
    })
}

fn call_retries_broad_exception(parsed: &ParsedFile, call: Node<'_>) -> bool {
    let Some(arguments) = call.child_by_field_name("arguments") else {
        return false;
    };
    let arguments: Vec<_> = named_children(arguments)
        .into_iter()
        .filter(|child| child.kind() != "comment")
        .collect();
    if arguments.is_empty() {
        return true;
    }
    let mut candidates = positional_arguments(&arguments);
    if let Some(&explicit) = keyword_values(parsed, &arguments).get("exception_types") {
        candidates.push(explicit);
    }
    candidates.into_iter().any(|item| broad_exception(parsed, item))
}

fn broad_exception(parsed: &ParsedFile, node: Node<'_>) -> bool {
    if matches!(node.kind(), "tuple" | "parenthesized_expression") {
        return named_children(node)
            .into_iter()
            .any(|child| broad_exception(parsed, child));
    }
    BROAD_EXCEPTIONS.contains(&parsed.node_text(node))
}

fn is_stop_never(parsed: &ParsedFile, stop_expr: Node<'_>, bindings: &Bindings) -> bool {
    let raw = crate::checks::boundaries::execution_b::common::expression_head(parsed, stop_expr);
    qualified_callee(raw.as_ref(), bindings).is_some_and(|name| STOP_NEVER.contains(&name.as_str()))
}
