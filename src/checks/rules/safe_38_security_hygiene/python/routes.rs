use super::super::context::{comparison_secret, python_random_context};
use super::super::error_finding;
use crate::checks::boundaries::data_flow::common::{extend_findings, has_unnamed_operator};
use crate::reports::findings::Finding;
use crate::syntax::calls::callee_of;
use crate::syntax::python_calls::qualified_callee;
use crate::syntax::python_strings::is_constant_string;
use crate::syntax::{ParsedFile, named_children};
use rustc_hash::FxHashSet;
use std::collections::HashMap;
use tree_sitter::Node;

const ROUTE_METHODS: &[&str] = &[
    "get",
    "post",
    "put",
    "patch",
    "delete",
    "options",
    "head",
    "api_route",
    "route",
];
const ROUTE_RECEIVERS: &[&str] = &["app", "router", "bp"];
const ROUTE_RECEIVER_SUFFIXES: &[&str] = &["_app", "_router", "_bp"];
pub(super) const WEB_FRAMEWORKS: &[&str] = &[
    "fastapi",
    "starlette",
    "flask",
    "litestar",
    "sanic",
    "quart",
    "aiohttp",
    "bottle",
];
const IGNORED_ROUTE_PARAMS: &[&str] = &["self", "cls", "request", "response", "req", "res", "db", "session"];
const PYTHON_RANDOM_CALLS: &[&str] = &[
    "random.choice",
    "random.choices",
    "random.randint",
    "random.randrange",
    "random.randbytes",
    "random.getrandbits",
    "random.random",
];
const EQ_OPS: &[&str] = &["==", "!="];
const TRIVIAL_LITERAL_KINDS: &[&str] = &["none", "true", "false", "integer", "float"];
const COMPARE_FIX: &str = "use hmac.compare_digest() for constant-time secret comparison";
const RANDOM_FIX: &str = "use the secrets module instead of random for security-sensitive values";

fn parameter_name(parsed: &ParsedFile, param: Node<'_>) -> String {
    if param.kind() == "identifier" {
        return parsed.node_text(param).to_string();
    }
    if let Some(name) = parsed.text_of(param.child_by_field_name("name")) {
        return name.to_string();
    }
    named_children(param)
        .into_iter()
        .next()
        .map(|first| parsed.node_text(first).to_string())
        .unwrap_or_default()
}

pub(super) fn route_param_names(parsed: &ParsedFile, function: Node<'_>) -> FxHashSet<String> {
    let Some(params) = function.child_by_field_name("parameters") else {
        return FxHashSet::default();
    };
    named_children(params)
        .into_iter()
        .map(|param| parameter_name(parsed, param))
        .filter(|name| !name.is_empty() && !IGNORED_ROUTE_PARAMS.contains(&name.as_str()))
        .collect()
}

fn route_callee_tail(parsed: &ParsedFile, expression: Node<'_>, bindings: &HashMap<String, String>) -> Option<String> {
    let callee = callee_of(&parsed.text, expression);
    let (receiver, method) = callee
        .rsplit_once('.')
        .map_or(("", callee.as_ref()), |(receiver, method)| (receiver, method));
    if receiver.is_empty() || !ROUTE_METHODS.contains(&method) {
        return None;
    }
    let foreign = qualified_callee(&callee, bindings)
        .is_some_and(|qualified| !WEB_FRAMEWORKS.contains(&qualified.split('.').next().unwrap_or("")));
    if foreign {
        return None;
    }
    Some(receiver.rsplit('.').next().unwrap_or("").to_lowercase())
}

fn decorator_qualifies(
    parsed: &ParsedFile,
    child: Node<'_>,
    bindings: &HashMap<String, String>,
    has_web: bool,
) -> bool {
    if child.kind() != "decorator" {
        return false;
    }
    let Some(expression) = named_children(child)
        .into_iter()
        .next()
        .filter(|node| node.kind() == "call")
    else {
        return false;
    };
    let Some(tail) = route_callee_tail(parsed, expression, bindings) else {
        return false;
    };
    ROUTE_RECEIVERS.contains(&tail.as_str())
        || ROUTE_RECEIVER_SUFFIXES.iter().any(|suffix| tail.ends_with(suffix))
        || has_web
}

pub(super) fn is_route_decorated(
    parsed: &ParsedFile,
    decorated: Node<'_>,
    bindings: &HashMap<String, String>,
    has_web: bool,
) -> bool {
    named_children(decorated)
        .into_iter()
        .any(|child| decorator_qualifies(parsed, child, bindings, has_web))
}

fn is_trivial_py_operand(parsed: &ParsedFile, node: Node<'_>) -> bool {
    if TRIVIAL_LITERAL_KINDS.contains(&node.kind()) {
        return true;
    }
    is_constant_string(node) && parsed.node_text(node).trim_matches(['"', '\'']).is_empty()
}

fn comparison_finding(parsed: &ParsedFile, node: Node<'_>) -> Option<Finding> {
    let named = named_children(node);
    let right = named.last().copied()?;
    let left = named[0];
    if named.len() < 2 || !has_unnamed_operator(node, EQ_OPS) {
        return None;
    }
    if is_trivial_py_operand(parsed, left) || is_trivial_py_operand(parsed, right) {
        return None;
    }
    let secret = comparison_secret(parsed, left, right, "attribute", "attribute")?;
    let message = format!("non-constant-time comparison on '{secret}'; {COMPARE_FIX}");
    Some(error_finding(parsed, node, message))
}

fn py_comparison_findings(parsed: &ParsedFile, findings: &mut Vec<Finding>) {
    extend_findings(parsed.nodes_of(&["comparison_operator"]), findings, |node| {
        comparison_finding(parsed, node)
    });
}

fn py_random_findings(
    parsed: &ParsedFile,
    bindings: &HashMap<String, String>,
    calls: &[Node<'_>],
    findings: &mut Vec<Finding>,
) {
    extend_findings(calls.iter().copied(), findings, |call| {
        let callee = callee_of(&parsed.text, call);
        let qualified = qualified_callee(&callee, bindings);
        let target = qualified.as_deref().unwrap_or(callee.as_ref());
        if !PYTHON_RANDOM_CALLS.contains(&target) {
            return None;
        }
        let context = python_random_context(parsed, call)?;
        let message = format!("uses non-cryptographic '{target}()' for '{context}'; {RANDOM_FIX}");
        Some(error_finding(parsed, call, message))
    });
}

pub(super) fn scan_python_crypto(
    parsed: &ParsedFile,
    bindings: &HashMap<String, String>,
    calls: &[Node<'_>],
    findings: &mut Vec<Finding>,
) {
    if parsed.text.contains("==") || parsed.text.contains("!=") {
        py_comparison_findings(parsed, findings);
    }
    if parsed.text.contains("random") || bindings.values().any(|value| value.starts_with("random.")) {
        py_random_findings(parsed, bindings, calls, findings);
    }
}
