use super::super::{error_finding, warning_finding};
use crate::checks::boundaries::data_flow::common::extend_findings;
use crate::reports::findings::Finding;
use crate::syntax::calls::callee_of;
use crate::syntax::parsing::compact_text;
use crate::syntax::python_scopes::ancestors;
use crate::syntax::{ParsedFile, named_children};
use tree_sitter::Node;

const TLS_MSG: &str = "disables TLS certificate verification ({}); keep TLS verification enabled";
const COOKIE_MSG: &str =
    "cookie options explicitly disable '{}' (false); keep auth/session cookies httpOnly and secure";
const COOKIE_METHODS: &[&str] = &["cookie", "setCookie", "set"];
const HTTP_5XX_MIN: i64 = 500;
const HTTP_5XX_MAX: i64 = 599;
const MIN_TWO_ARGS: usize = 2;
const EXPRESS_SEND_METHODS: &[&str] = &["json", "send"];
const EXPRESS_STATUS_METHODS: &[&str] = &["status", "code"];
const EXPRESS_RECEIVERS: &[&str] = &["res", "response", "reply"];
const HONO_RECEIVERS: &[&str] = &["c", "ctx"];
const HONO_METHODS: &[&str] = &["json", "text"];
const WEB_RESPONSE_CALLEES: &[&str] = &["NextResponse.json", "Response.json"];
fn in_cookie_call(parsed: &ParsedFile, node: Node<'_>) -> bool {
    for ancestor in ancestors(node) {
        if ancestor.kind() == "call_expression" {
            let tail = callee_of(&parsed.text, ancestor);
            return COOKIE_METHODS.contains(&tail.rsplit('.').next().unwrap_or(""));
        }
    }
    false
}
fn pair_finding(parsed: &ParsedFile, pair: Node<'_>, key: &str) -> Option<Finding> {
    if key == "rejectUnauthorized" {
        return Some(error_finding(
            parsed,
            pair,
            TLS_MSG.replace("{}", "rejectUnauthorized: false"),
        ));
    }
    if matches!(key, "httpOnly" | "secure") && in_cookie_call(parsed, pair) {
        return Some(warning_finding(parsed, pair, COOKIE_MSG.replace("{}", key)));
    }
    None
}
fn false_pair_finding(parsed: &ParsedFile, pair: Node<'_>) -> Option<Finding> {
    if !pair
        .child_by_field_name("value")
        .is_some_and(|value| value.kind() == "false")
    {
        return None;
    }
    let key = parsed
        .text_of(pair.child_by_field_name("key"))
        .unwrap_or("")
        .trim_matches(['"', '\'']);
    pair_finding(parsed, pair, key)
}
fn tls_and_cookie_pair_findings(parsed: &ParsedFile, findings: &mut Vec<Finding>) {
    extend_findings(parsed.nodes_of(&["pair"]), findings, |pair| {
        false_pair_finding(parsed, pair)
    });
}
fn tls_env_findings(parsed: &ParsedFile, findings: &mut Vec<Finding>) {
    if !parsed.text.contains("NODE_TLS_REJECT_UNAUTHORIZED") {
        return;
    }
    extend_findings(parsed.nodes_of(&["assignment_expression"]), findings, |assign| {
        let left = parsed.text_of(assign.child_by_field_name("left")).unwrap_or("");
        let right = parsed
            .text_of(assign.child_by_field_name("right"))
            .unwrap_or("")
            .trim_matches(['"', '\'']);
        (left.ends_with("NODE_TLS_REJECT_UNAUTHORIZED") && right == "0")
            .then(|| error_finding(parsed, assign, TLS_MSG.replace("{}", "NODE_TLS_REJECT_UNAUTHORIZED=0")))
    });
}
pub(super) fn tls_findings(parsed: &ParsedFile, findings: &mut Vec<Finding>) {
    let text = &parsed.text;
    if (text.contains("rejectUnauthorized") || text.contains("httpOnly") || text.contains("secure"))
        && text.contains("false")
    {
        tls_and_cookie_pair_findings(parsed, findings);
    }
    tls_env_findings(parsed, findings);
}

fn int_literal(parsed: &ParsedFile, node: Option<Node<'_>>) -> Option<i64> {
    let node = node.filter(|node| node.kind() == "number")?;
    parsed.node_text(node).parse::<i64>().ok()
}
fn status_from_options_obj(parsed: &ParsedFile, node: Option<Node<'_>>) -> Option<i64> {
    let node = node.filter(|node| node.kind() == "object")?;
    for pair in named_children(node) {
        if pair.kind() == "pair" && parsed.text_of(pair.child_by_field_name("key")) == Some("status") {
            return int_literal(parsed, pair.child_by_field_name("value"));
        }
    }
    None
}
fn second_status(parsed: &ParsedFile, args: &[Node<'_>]) -> Option<i64> {
    if args.len() < MIN_TWO_ARGS {
        return None;
    }
    status_from_options_obj(parsed, args.get(1).copied())
}
fn second_int_status(parsed: &ParsedFile, args: &[Node<'_>]) -> Option<i64> {
    if args.len() < MIN_TWO_ARGS {
        return None;
    }
    args.get(1).and_then(|arg| int_literal(parsed, Some(*arg)))
}
fn express_chain_status(parsed: &ParsedFile, object: Node<'_>) -> Option<Option<i64>> {
    let inner_function = object
        .child_by_field_name("function")
        .filter(|inner| inner.kind() == "member_expression")?;
    let inner_method = parsed
        .text_of(inner_function.child_by_field_name("property"))
        .unwrap_or("");
    let inner_object = compact_text(&parsed.text, inner_function.child_by_field_name("object"))
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_string();
    if !EXPRESS_STATUS_METHODS.contains(&inner_method) || !EXPRESS_RECEIVERS.contains(&inner_object.as_str()) {
        return None;
    }
    let args = object.child_by_field_name("arguments");
    let status = args
        .filter(|args| args.named_child_count() > 0)
        .and_then(|args| int_literal(parsed, args.named_child(0)));
    Some(status)
}
fn express_response_status(parsed: &ParsedFile, call: Node<'_>) -> (bool, Option<i64>) {
    let Some(function) = call
        .child_by_field_name("function")
        .filter(|fun| fun.kind() == "member_expression")
    else {
        return (false, None);
    };
    let method = parsed.text_of(function.child_by_field_name("property")).unwrap_or("");
    if !EXPRESS_SEND_METHODS.contains(&method) {
        return (false, None);
    }
    let Some(object) = function.child_by_field_name("object") else {
        return (false, None);
    };
    if object.kind() == "identifier" && EXPRESS_RECEIVERS.contains(&parsed.node_text(object)) {
        return (true, None);
    }
    match express_chain_status(parsed, object) {
        Some(status) => (true, status),
        None => (false, None),
    }
}
fn new_response_info(parsed: &ParsedFile, node: Node<'_>, args: &[Node<'_>]) -> (bool, Option<i64>) {
    let constructor = compact_text(&parsed.text, node.child_by_field_name("constructor"));
    if constructor == "Response" || constructor == "NextResponse" {
        return (true, second_status(parsed, args));
    }
    (false, None)
}
fn call_response_info(parsed: &ParsedFile, node: Node<'_>, args: &[Node<'_>]) -> (bool, Option<i64>) {
    let callee = callee_of(&parsed.text, node);
    if WEB_RESPONSE_CALLEES.contains(&callee.as_ref()) {
        return (true, second_status(parsed, args));
    }
    if let Some((receiver, method)) = callee.rsplit_once('.')
        && HONO_RECEIVERS.contains(&receiver)
        && HONO_METHODS.contains(&method)
    {
        return (true, second_int_status(parsed, args));
    }
    express_response_status(parsed, node)
}
pub(super) fn http_response_info(parsed: &ParsedFile, node: Node<'_>) -> (bool, Option<i64>) {
    let args: Vec<Node<'_>> = node
        .child_by_field_name("arguments")
        .map(named_children)
        .unwrap_or_default();
    if node.kind() == "new_expression" {
        return new_response_info(parsed, node, &args);
    }
    call_response_info(parsed, node, &args)
}
pub(super) fn is_5xx(status: Option<i64>) -> bool {
    status.is_some_and(|status| (HTTP_5XX_MIN..=HTTP_5XX_MAX).contains(&status))
}
