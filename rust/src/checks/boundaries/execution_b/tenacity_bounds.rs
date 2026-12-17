use std::sync::LazyLock;

use rustc_hash::FxHashSet;
use tree_sitter::Node;

use super::common::{
    Bindings, Keywords, callee_of, children, finding, first_named, import_bindings, positional_arguments,
    qualified_call, qualified_callee,
};
use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::{is_async, line_of, typed_subtree_nodes};
use crate::syntax::{Language, ParsedFile};

const CHECK_ID: &str = "SAFE-23";
const STOP_FIX: &str = "pass an explicit stop= policy (such as stop_after_attempt(...) or stop_after_delay(...))";
const WAIT_FIX: &str = "pass an explicit wait= backoff policy (such as wait_exponential_jitter(...))";
const ASYNC_RETRYING_MSG: &str = "use AsyncRetrying inside async def instead of blocking Retrying";
const BROAD_RETRY_MSG: &str = "do not retry bare Exception/BaseException; narrow to transient network/timeout errors";
const MISSING_RETRY_MSG: &str = "pass an explicit retry= predicate (e.g. retry_if_exception_type(TimeoutError)) so non-transient bugs like ValueError/TypeError are not retried";
const JITTER_MSG: &str = "add jitter (wait_exponential_jitter or + wait_random) to avoid retry storms";
const RERAISE_MSG: &str = "pass reraise=True so callers receive the real exception instead of RetryError";

static TENACITY_CALLS: LazyLock<FxHashSet<&'static str>> = LazyLock::new(|| {
    [
        "tenacity.retry",
        "tenacity.Retrying",
        "tenacity.AsyncRetrying",
        "tenacity.asyncio.AsyncRetrying",
    ]
    .into_iter()
    .collect()
});
static RETRY_EXC_TYPE_CALLS: LazyLock<FxHashSet<&'static str>> = LazyLock::new(|| {
    [
        "tenacity.retry_if_exception_type",
        "tenacity.retry.retry_if_exception_type",
    ]
    .into_iter()
    .collect()
});
static STOP_NEVER_TARGETS: LazyLock<FxHashSet<&'static str>> = LazyLock::new(|| {
    ["tenacity.stop_never", "tenacity.stop.stop_never"]
        .into_iter()
        .collect()
});
static WAIT_NONE_TARGETS: LazyLock<FxHashSet<&'static str>> =
    LazyLock::new(|| ["tenacity.wait_none", "tenacity.wait.wait_none"].into_iter().collect());
static BROAD_EXCEPTIONS: LazyLock<FxHashSet<&'static str>> = LazyLock::new(|| {
    [
        "Exception",
        "BaseException",
        "builtins.Exception",
        "builtins.BaseException",
    ]
    .into_iter()
    .collect()
});
static JITTERLESS_WAITS: LazyLock<FxHashSet<&'static str>> = LazyLock::new(|| {
    [
        "tenacity.wait_fixed",
        "tenacity.wait_exponential",
        "tenacity.wait.wait_fixed",
        "tenacity.wait.wait_exponential",
    ]
    .into_iter()
    .collect()
});
static JITTER_WAITS: LazyLock<FxHashSet<&'static str>> = LazyLock::new(|| {
    [
        "tenacity.wait_random",
        "tenacity.wait_exponential_jitter",
        "tenacity.wait_random_exponential",
        "tenacity.wait.wait_random",
        "tenacity.wait.wait_exponential_jitter",
        "tenacity.wait.wait_random_exponential",
    ]
    .into_iter()
    .collect()
});

fn call_keywords<'text, 'tree>(parsed: &'text ParsedFile, call: Node<'tree>) -> (Keywords<'text, 'tree>, bool) {
    let Some(argument_node) = call.child_by_field_name("arguments") else {
        return (Keywords::default(), false);
    };
    let arguments = children(argument_node);
    let has_splat = arguments.iter().any(|child| child.kind() == "dictionary_splat");
    (super::common::keyword_values(parsed, &arguments), has_splat)
}

fn in_async_function(node: Node<'_>) -> bool {
    let mut parent = node.parent();
    while let Some(current) = parent {
        if current.kind() == "function_definition" {
            return is_async(current);
        }
        if current.kind() == "lambda" {
            return false;
        }
        parent = current.parent();
    }
    false
}

fn exception_names<'text>(parsed: &'text ParsedFile, node: Node<'_>, names: &mut Vec<&'text str>) {
    if matches!(node.kind(), "tuple" | "parenthesized_expression") {
        for child in children(node) {
            exception_names(parsed, child, names);
        }
        return;
    }
    names.push(parsed.node_text(node));
}

fn call_retries_broad_exception(parsed: &ParsedFile, call: Node<'_>) -> bool {
    let Some(argument_node) = call.child_by_field_name("arguments") else {
        return false;
    };
    let arguments: Vec<_> = children(argument_node)
        .into_iter()
        .filter(|child| child.kind() != "comment")
        .collect();
    if arguments.is_empty() {
        return true;
    }
    let mut candidates = positional_arguments(&arguments);
    let keywords = super::common::keyword_values(parsed, &arguments);
    if let Some(explicit) = keywords.get("exception_types") {
        candidates.push(*explicit);
    }
    candidates.into_iter().any(|item| {
        let mut names = Vec::new();
        exception_names(parsed, item, &mut names);
        names.into_iter().any(|name| BROAD_EXCEPTIONS.contains(name))
    })
}

fn has_broad_retry(parsed: &ParsedFile, retry_expr: Node<'_>, bindings: &Bindings) -> bool {
    typed_subtree_nodes(retry_expr, &["call"]).into_iter().any(|call| {
        qualified_call(parsed, call, bindings).is_some_and(|qualified| {
            RETRY_EXC_TYPE_CALLS.contains(qualified.as_str()) && call_retries_broad_exception(parsed, call)
        })
    })
}

fn is_stop_never(parsed: &ParsedFile, stop_expr: Node<'_>, bindings: &Bindings) -> bool {
    let raw = if stop_expr.kind() == "call" {
        callee_of(parsed, stop_expr)
    } else {
        parsed.node_text(stop_expr).into()
    };
    qualified_callee(raw.as_ref(), bindings).is_some_and(|qualified| STOP_NEVER_TARGETS.contains(qualified.as_str()))
}

fn called_targets(parsed: &ParsedFile, expression: Node<'_>, bindings: &Bindings) -> FxHashSet<Option<String>> {
    typed_subtree_nodes(expression, &["call"])
        .into_iter()
        .map(|call| qualified_call(parsed, call, bindings))
        .collect()
}

fn is_wait_none(parsed: &ParsedFile, wait_expr: Node<'_>, bindings: &Bindings) -> bool {
    let called = called_targets(parsed, wait_expr, bindings);
    if !called.is_empty() {
        return called
            .into_iter()
            .all(|target| target.as_deref().is_some_and(|name| WAIT_NONE_TARGETS.contains(name)));
    }
    qualified_callee(parsed.node_text(wait_expr), bindings)
        .is_some_and(|qualified| WAIT_NONE_TARGETS.contains(qualified.as_str()))
}

fn is_jitterless_wait(parsed: &ParsedFile, wait_expr: Node<'_>, bindings: &Bindings) -> bool {
    let called = called_targets(parsed, wait_expr, bindings);
    let has_jitterless = called
        .iter()
        .any(|target| target.as_deref().is_some_and(|name| JITTERLESS_WAITS.contains(name)));
    let has_jitter = called
        .iter()
        .any(|target| target.as_deref().is_some_and(|name| JITTER_WAITS.contains(name)));
    has_jitterless && !has_jitter
}

fn missing_reraise_with_text(parsed: &ParsedFile, keywords: &Keywords<'_, '_>) -> bool {
    if let Some(&callback) = keywords.get("retry_error_callback")
        && parsed.node_text(callback).trim_matches(['(', ')', ' ']) != "None"
    {
        return false;
    }
    keywords
        .get("reraise")
        .is_none_or(|&reraise| parsed.node_text(reraise).trim_matches(['(', ')', ' ']) == "False")
}

fn explicit_arg_findings(
    parsed: &ParsedFile,
    call: Node<'_>,
    qualified: &str,
    keywords: &Keywords<'_, '_>,
    bindings: &Bindings,
) -> Vec<Finding> {
    let mut findings = Vec::new();
    let line = line_of(call);
    if let Some(&retry_expr) = keywords.get("retry")
        && has_broad_retry(parsed, retry_expr, bindings)
    {
        findings.push(finding(parsed, CHECK_ID, line, Severity::Error, BROAD_RETRY_MSG));
    }
    if let Some(&stop_expr) = keywords.get("stop")
        && is_stop_never(parsed, stop_expr, bindings)
    {
        findings.push(finding(
            parsed,
            CHECK_ID,
            line,
            Severity::Error,
            format!("'{qualified}()' uses 'stop=stop_never' and can retry forever; {STOP_FIX}"),
        ));
    }
    if let Some(&wait_expr) = keywords.get("wait") {
        if is_wait_none(parsed, wait_expr, bindings) {
            findings.push(finding(
                parsed,
                CHECK_ID,
                line,
                Severity::Error,
                format!("'{qualified}()' uses 'wait=wait_none()' with no backoff; {WAIT_FIX}"),
            ));
        } else if is_jitterless_wait(parsed, wait_expr, bindings) {
            findings.push(finding(parsed, CHECK_ID, line, Severity::Warning, JITTER_MSG));
        }
    }
    findings
}

fn call_findings(parsed: &ParsedFile, call: Node<'_>, bindings: &Bindings) -> Vec<Finding> {
    let Some(qualified) = qualified_call(parsed, call, bindings) else {
        return Vec::new();
    };
    if !TENACITY_CALLS.contains(qualified.as_str()) {
        return Vec::new();
    }
    let mut findings = Vec::new();
    let line = line_of(call);
    if qualified == "tenacity.Retrying" && in_async_function(call) {
        findings.push(finding(parsed, CHECK_ID, line, Severity::Error, ASYNC_RETRYING_MSG));
    }
    let (keywords, has_splat) = call_keywords(parsed, call);
    findings.extend(explicit_arg_findings(parsed, call, &qualified, &keywords, bindings));
    if has_splat {
        return findings;
    }
    if !keywords.contains_key("stop") {
        findings.push(finding(
            parsed,
            CHECK_ID,
            line,
            Severity::Error,
            format!("'{qualified}()' has no 'stop=' bound and can retry forever; {STOP_FIX}"),
        ));
    }
    if !keywords.contains_key("wait") {
        findings.push(finding(
            parsed,
            CHECK_ID,
            line,
            Severity::Error,
            format!("'{qualified}()' has no 'wait=' backoff and can cause retry storms; {WAIT_FIX}"),
        ));
    }
    if !keywords.contains_key("retry") {
        findings.push(finding(parsed, CHECK_ID, line, Severity::Warning, MISSING_RETRY_MSG));
    }
    if missing_reraise_with_text(parsed, &keywords) {
        findings.push(finding(parsed, CHECK_ID, line, Severity::Warning, RERAISE_MSG));
    }
    findings
}

fn bare_decorator_findings(parsed: &ParsedFile, bindings: &Bindings) -> Vec<Finding> {
    let mut findings = Vec::new();
    for decorator in parsed.nodes_of(&["decorator"]) {
        let Some(expr) = first_named(decorator) else {
            continue;
        };
        if expr.kind() == "call" {
            continue;
        }
        let raw = parsed.node_text(expr);
        if qualified_callee(raw, bindings).as_deref() != Some("tenacity.retry") {
            continue;
        }
        findings.push(finding(
            parsed,
            CHECK_ID,
            line_of(decorator),
            Severity::Error,
            format!("bare '@{raw}' has no 'stop=' or 'wait=' policy; {STOP_FIX} and {WAIT_FIX}"),
        ));
    }
    findings
}

pub fn check_tenacity_bounds(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.language != Language::Python || parsed.is_test || !parsed.text.contains("tenacity") {
        return Vec::new();
    }
    let bindings = import_bindings(parsed);
    if !bindings
        .values()
        .any(|target| target == "tenacity" || target.starts_with("tenacity."))
    {
        return Vec::new();
    }
    let mut findings = if parsed.has_kind("decorator") {
        bare_decorator_findings(parsed, &bindings)
    } else {
        Vec::new()
    };
    for call in parsed.nodes_of(&["call"]) {
        findings.extend(call_findings(parsed, call, &bindings));
    }
    findings
}

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "Bounded Tenacity Retries",
    summary: "Python tenacity.retry, Retrying, and AsyncRetrying calls (or bare @retry decorators) missing stop=, wait=, or reraise=True (without retry_error_callback), using sync Retrying inside async def, retrying bare Exception/BaseException, or using jitterless wait_fixed/wait_exponential. Calls unpacking **kwargs are exempt from missing-argument checks; tests are exempt.",
    languages: CheckLanguages::PythonOnly,
    run: check_tenacity_bounds,
};
