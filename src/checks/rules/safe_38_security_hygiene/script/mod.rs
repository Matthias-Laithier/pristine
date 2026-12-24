use super::{error_finding, is_secret_env_key};
use crate::checks::boundaries::data_flow::common::{extend_findings, push_line, script_string_literal};
use crate::clients::literals::string_content;
use crate::reports::findings::Finding;
use crate::syntax::calls::callee_of;
use crate::syntax::parsing::{compact_text, subtree_nodes};
use crate::syntax::python_scopes::ancestors;
use crate::syntax::{FUNCTION_KINDS, ParsedFile};
use crypto::scan_script_crypto;
use crypto::scan_script_web_security;
use paths::scan_script_paths;
use rustc_hash::FxHashSet;
use tls::{http_response_info, is_5xx};
use tree_sitter::Node;

const FALLBACK_OPS: &[&str] = &["||", "??"];
const FALLBACK_FIX: &str = "require the secret from the environment or secret manager without a hardcoded fallback";
const ERROR_EXPOSURE_FIX: &str = "return a generic error message and log full exception details server-side";
mod crypto;
mod paths;
mod tls;

fn process_env_key(parsed: &ParsedFile, node: Option<Node<'_>>) -> Option<String> {
    let node = node?;
    if compact_text(&parsed.text, node.child_by_field_name("object")).as_ref() != "process.env" {
        return None;
    }
    if node.kind() == "member_expression" {
        return parsed.text_of(node.child_by_field_name("property")).map(str::to_string);
    }
    if node.kind() == "subscript_expression" {
        return string_content(parsed, node.child_by_field_name("index"));
    }
    None
}

fn script_env_fallback_findings(parsed: &ParsedFile, binaries: &[Node<'_>], findings: &mut Vec<Finding>) {
    extend_findings(binaries.iter().copied(), findings, |expression| {
        if !FALLBACK_OPS.contains(&parsed.text_of(expression.child_by_field_name("operator")).unwrap_or("")) {
            return None;
        }
        let key = process_env_key(parsed, expression.child_by_field_name("left"))?;
        let fallback = script_string_literal(parsed, expression.child_by_field_name("right"))
            .filter(|content| !content.is_empty());
        (is_secret_env_key(&key) && fallback.is_some()).then(|| {
            let message = format!("hardcoded fallback default for secret '{key}'; {FALLBACK_FIX}");
            error_finding(parsed, expression, message)
        })
    });
}

fn has_response_hint(text: &str) -> bool {
    text.contains("Response") || text.contains("json") || text.contains("send") || text.contains("text")
}

fn scan_script_defaults_and_errors(parsed: &ParsedFile, binaries: &[Node<'_>], findings: &mut Vec<Finding>) {
    if parsed.text.contains("process.env") && (parsed.text.contains("||") || parsed.text.contains("??")) {
        script_env_fallback_findings(parsed, binaries, findings);
    }
    if parsed.text.contains("catch") && has_response_hint(&parsed.text) {
        script_http_error_findings(parsed, findings);
    }
}

pub(super) fn scan_script(parsed: &ParsedFile, findings: &mut Vec<Finding>) {
    let text = &parsed.text;
    let needs_env = text.contains("process.env") && (text.contains("||") || text.contains("??"));
    let needs_cmp = (text.contains("==") || text.contains("!=")) && super::secret_names::has_comparison_hint(text);
    let binaries = if needs_env || needs_cmp {
        parsed.nodes_of(&["binary_expression"])
    } else {
        Vec::new()
    };
    let needs_calls = text.contains("Math.random")
        || ["Storage.setItem", "addEventListener", "createHash", "algorithms"]
            .iter()
            .any(|token| text.contains(token));
    let calls = if needs_calls {
        parsed.nodes_of(&["call_expression"])
    } else {
        Vec::new()
    };
    scan_script_defaults_and_errors(parsed, &binaries, findings);
    scan_script_crypto(parsed, &binaries, &calls, findings);
    scan_script_paths(parsed, findings);
    scan_script_web_security(parsed, &calls, findings);
}

fn catch_param_name(parsed: &ParsedFile, clause: Node<'_>) -> Option<String> {
    let param = clause.child_by_field_name("parameter")?;
    (param.kind() == "identifier").then(|| parsed.node_text(param).to_string())
}

fn enclosing_catch_vars(parsed: &ParsedFile, node: Node<'_>) -> FxHashSet<String> {
    let mut names = FxHashSet::default();
    for ancestor in ancestors(node) {
        if FUNCTION_KINDS.contains(&ancestor.kind()) {
            break;
        }
        if ancestor.kind() == "catch_clause"
            && let Some(name) = catch_param_name(parsed, ancestor)
        {
            names.insert(name);
        }
    }
    names
}

fn is_string_of_catch(parsed: &ParsedFile, sub: Node<'_>, catch_vars: &FxHashSet<String>) -> bool {
    if sub.kind() != "call_expression" || callee_of(&parsed.text, sub) != "String" {
        return false;
    }
    let first = sub
        .child_by_field_name("arguments")
        .filter(|args| args.named_child_count() > 0)
        .and_then(|args| args.named_child(0));
    first.is_some_and(|first| first.kind() == "identifier" && catch_vars.contains(parsed.node_text(first)))
}

fn is_template_of_catch(parsed: &ParsedFile, sub: Node<'_>, catch_vars: &FxHashSet<String>) -> bool {
    sub.kind() == "template_substitution"
        && subtree_nodes(sub)
            .into_iter()
            .any(|node| node.kind() == "identifier" && catch_vars.contains(parsed.node_text(node)))
}

fn member_error_kind(
    parsed: &ParsedFile,
    sub: Node<'_>,
    catch_vars: &FxHashSet<String>,
    is_5xx: bool,
) -> Option<&'static str> {
    if sub.kind() != "member_expression" {
        return None;
    }
    let object = parsed.text_of(sub.child_by_field_name("object")).unwrap_or("");
    if !catch_vars.contains(object) {
        return None;
    }
    let property = parsed.text_of(sub.child_by_field_name("property")).unwrap_or("");
    if property == "stack" {
        return Some("stack trace");
    }
    (is_5xx && property == "message").then_some("raw error message")
}

fn message_wrapper(parsed: &ParsedFile, sub: Node<'_>, catch_vars: &FxHashSet<String>) -> bool {
    is_string_of_catch(parsed, sub, catch_vars) || is_template_of_catch(parsed, sub, catch_vars)
}

fn exposed_error_kind(
    parsed: &ParsedFile,
    args: Node<'_>,
    catch_vars: &FxHashSet<String>,
    is_5xx: bool,
) -> Option<&'static str> {
    let mut found_message = false;
    for sub in subtree_nodes(args) {
        let kind = member_error_kind(parsed, sub, catch_vars, is_5xx);
        if kind == Some("stack trace") {
            return kind;
        }
        if kind.is_some() || (is_5xx && message_wrapper(parsed, sub, catch_vars)) {
            found_message = true;
        }
    }
    found_message.then_some("raw error message")
}

fn response_finding(parsed: &ParsedFile, node: Node<'_>, kind: &str) -> Finding {
    let message = format!("exposes {kind} in HTTP response; {ERROR_EXPOSURE_FIX}");
    error_finding(parsed, node, message)
}

pub(super) fn script_http_error_findings(parsed: &ParsedFile, findings: &mut Vec<Finding>) {
    let mut reported: Vec<usize> = Vec::new();
    for node in parsed.nodes_of(&["call_expression", "new_expression"]) {
        let (is_response, status) = http_response_info(parsed, node);
        if !is_response {
            continue;
        }
        let Some(args) = node.child_by_field_name("arguments") else {
            continue;
        };
        let catch_vars = enclosing_catch_vars(parsed, node);
        if catch_vars.is_empty() {
            continue;
        }
        if let Some(kind) = exposed_error_kind(parsed, args, &catch_vars, is_5xx(status)) {
            push_line(findings, &mut reported, response_finding(parsed, node, kind));
        }
    }
}
