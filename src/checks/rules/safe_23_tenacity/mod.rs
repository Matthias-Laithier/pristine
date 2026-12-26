mod policies;

use tree_sitter::Node;

use crate::checks::boundaries::execution_b::common::{
    Bindings, Keywords, call_arguments, error, keyword_values, qualified_call, qualified_callee, warning,
};
use crate::checks::definitions::{CheckLanguages, FileCheck, FindingScope};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::Finding;
use crate::syntax::parsing::{is_async, line_of};
use crate::syntax::{Language, ParsedFile};
use policies::{STOP_FIX, WAIT_FIX, explicit_arg_findings};

const CHECK_ID: &str = "SAFE-23";
const TENACITY_CALLS: &[&str] = &[
    "tenacity.retry",
    "tenacity.Retrying",
    "tenacity.AsyncRetrying",
    "tenacity.asyncio.AsyncRetrying",
];
const ASYNC_RETRYING_MSG: &str = "use AsyncRetrying inside async def instead of blocking Retrying";
const MISSING_RETRY_MSG: &str = "pass an explicit retry= predicate (e.g. retry_if_exception_type(TimeoutError)) so non-transient bugs like ValueError/TypeError are not retried";
const RERAISE_MSG: &str = "pass reraise=True so callers receive the real exception instead of RetryError";
const MISSING_POLICY: &[(&str, &str, &str)] = &[
    ("stop", "bound and can retry forever", STOP_FIX),
    ("wait", "backoff and can cause retry storms", WAIT_FIX),
];

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    anchor: FindingScope::Line,
    title: "Bounded Tenacity Retries",
    summary: concat!(
        "Python tenacity.retry, Retrying, and AsyncRetrying calls (or bare @retry decorators) missing stop=, wait=, or ",
        "reraise=True (without retry_error_callback), using sync Retrying inside async def, retrying bare ",
        "Exception/BaseException, or using jitterless wait_fixed/wait_exponential. Calls unpacking **kwargs are exempt ",
        "from missing-argument checks; tests are exempt."
    ),
    languages: CheckLanguages::PythonOnly,
    run: check_tenacity_bounds,
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = None;

pub fn check_tenacity_bounds(parsed: &ParsedFile) -> Vec<Finding> {
    let text = &parsed.text;
    if parsed.language != Language::Python
        || parsed.is_test
        || !text.contains("tenacity")
        || !text.contains("import")
        || (!text.contains("retry") && !text.contains("Retrying"))
    {
        return Vec::new();
    }
    let bindings = crate::clients::syntax::import_bindings(parsed);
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

fn in_async_function(node: Node<'_>) -> bool {
    let mut parent = node.parent();
    while let Some(current) = parent {
        match current.kind() {
            "function_definition" => return is_async(current),
            "lambda" => return false,
            _ => parent = current.parent(),
        }
    }
    false
}

fn call_findings(parsed: &ParsedFile, call: Node<'_>, bindings: &Bindings) -> Vec<Finding> {
    let Some(qualified) = qualified_call(parsed, call, bindings) else {
        return Vec::new();
    };
    if !TENACITY_CALLS.contains(&qualified.as_str()) {
        return Vec::new();
    }
    let line = line_of(call);
    let arguments = call_arguments(call);
    let has_splat = arguments.iter().any(|child| child.kind() == "dictionary_splat");
    let keywords = keyword_values(parsed, &arguments);
    let mut findings = Vec::new();
    if qualified == "tenacity.Retrying" && in_async_function(call) {
        findings.push(error(parsed, CHECK_ID, line, ASYNC_RETRYING_MSG));
    }
    findings.extend(explicit_arg_findings(parsed, call, &qualified, &keywords, bindings));
    if !has_splat {
        findings.extend(missing_policy_findings(parsed, &qualified, line, &keywords));
    }
    findings
}

fn missing_policy_findings(
    parsed: &ParsedFile,
    qualified: &str,
    line: usize,
    keywords: &Keywords<'_, '_>,
) -> Vec<Finding> {
    let mut findings = Vec::new();
    for (name, problem, fix) in MISSING_POLICY {
        if !keywords.contains_key(name) {
            let message = format!("'{qualified}()' has no '{name}=' {problem}; {fix}");
            findings.push(error(parsed, CHECK_ID, line, message));
        }
    }
    if !keywords.contains_key("retry") {
        findings.push(warning(parsed, CHECK_ID, line, MISSING_RETRY_MSG));
    }
    if missing_reraise(parsed, keywords) {
        findings.push(warning(parsed, CHECK_ID, line, RERAISE_MSG));
    }
    findings
}

fn missing_reraise(parsed: &ParsedFile, keywords: &Keywords<'_, '_>) -> bool {
    let trimmed = |node: Node<'_>| parsed.node_text(node).trim_matches(['(', ')', ' ']);
    if keywords
        .get("retry_error_callback")
        .is_some_and(|&callback| trimmed(callback) != "None")
    {
        return false;
    }
    keywords
        .get("reraise")
        .is_none_or(|&reraise| trimmed(reraise) == "False")
}

fn bare_decorator_findings(parsed: &ParsedFile, bindings: &Bindings) -> Vec<Finding> {
    parsed
        .nodes_of(&["decorator"])
        .into_iter()
        .filter_map(|decorator| {
            let expr = decorator.named_child(0).filter(|expr| expr.kind() != "call")?;
            let raw = parsed.node_text(expr);
            (qualified_callee(raw, bindings).as_deref() == Some("tenacity.retry")).then(|| {
                let message = format!("bare '@{raw}' has no 'stop=' or 'wait=' policy; {STOP_FIX} and {WAIT_FIX}");
                error(parsed, CHECK_ID, line_of(decorator), message)
            })
        })
        .collect()
}

#[cfg(test)]
mod tests;
