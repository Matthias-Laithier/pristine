use super::{error_finding, is_secret_env_key};
use crate::checks::boundaries::data_flow::common::{extend_findings, push_line, script_string_literal};
use crate::clients::literals::string_content;
use crate::reports::findings::Finding;
use crate::syntax::calls::callee_of;
use crate::syntax::fields::{child_by_field_id, field_ids};
use crate::syntax::parsing::{compact_text, subtree_nodes};
use crate::syntax::python_scopes::ancestors;
use crate::syntax::{FUNCTION_KINDS, ParsedFile};
use call_hints::{CallHints, extra_fields};
use crypto::scan_script_crypto;
use crypto::scan_script_web_security;
use paths::scan_script_paths;
use rustc_hash::FxHashSet;
use tls::{http_response_info, is_5xx};
use tree_sitter::Node;

const FALLBACK_OPS: &[&str] = &["||", "??"];
const FALLBACK_FIX: &str = "require the secret from the environment or secret manager without a hardcoded fallback";
const ERROR_EXPOSURE_FIX: &str = "return a generic error message and log full exception details server-side";
mod call_hints;
mod crypto;
mod paths;
mod tls;

fn process_env_key(parsed: &ParsedFile, node: Option<Node<'_>>) -> Option<String> {
    let (node, ids, extra) = (node?, field_ids(parsed.language), extra_fields(parsed.language));
    if compact_text(&parsed.text, child_by_field_id(node, ids.object)).as_ref() != "process.env" {
        return None;
    }
    match parsed.kind_of(node) {
        "member_expression" => parsed
            .text_of(child_by_field_id(node, extra.property))
            .map(str::to_string),
        "subscript_expression" => string_content(parsed, child_by_field_id(node, extra.index)),
        _ => None,
    }
}

fn script_env_fallback_findings(parsed: &ParsedFile, binaries: &[Node<'_>], findings: &mut Vec<Finding>) {
    let ids = field_ids(parsed.language);
    extend_findings(binaries.iter().copied(), findings, |expression| {
        if !FALLBACK_OPS.contains(
            &parsed
                .text_of(child_by_field_id(expression, ids.operator))
                .unwrap_or(""),
        ) {
            return None;
        }
        let key = process_env_key(parsed, child_by_field_id(expression, ids.left))?;
        let fallback = script_string_literal(parsed, child_by_field_id(expression, ids.right))
            .filter(|content| !content.is_empty());
        (is_secret_env_key(&key) && fallback.is_some()).then(|| {
            let message = format!("hardcoded fallback default for secret '{key}'; {FALLBACK_FIX}");
            error_finding(parsed, expression, message)
        })
    });
}

fn scan_script_defaults_and_errors(
    parsed: &ParsedFile,
    binaries: &[Node<'_>],
    hints: CallHints,
    findings: &mut Vec<Finding>,
) {
    if hints.needs_env() {
        script_env_fallback_findings(parsed, binaries, findings);
    }
    if hints.needs_http_errors() {
        script_http_error_findings(parsed, findings);
    }
}

pub(super) fn scan_script(parsed: &ParsedFile, findings: &mut Vec<Finding>) {
    let hints = CallHints::from_text(&parsed.text);
    let needs_cmp = hints.has_cmp_op() && super::secret_names::has_comparison_hint(&parsed.text);
    let binaries = if hints.needs_env() || needs_cmp {
        parsed.nodes_of(&["binary_expression"])
    } else {
        Vec::new()
    };
    let calls = if hints.math_random() || hints.any_web_call() {
        parsed.nodes_of(&["call_expression"])
    } else {
        Vec::new()
    };
    scan_script_defaults_and_errors(parsed, &binaries, hints, findings);
    scan_script_crypto(parsed, &binaries, &calls, hints, needs_cmp, findings);
    if hints.needs_paths() {
        scan_script_paths(parsed, findings);
    }
    scan_script_web_security(parsed, &calls, hints, findings);
}

fn catch_param_name(parsed: &ParsedFile, clause: Node<'_>) -> Option<String> {
    let param = child_by_field_id(clause, field_ids(parsed.language).parameter)?;
    (parsed.kind_of(param) == "identifier").then(|| parsed.node_text(param).to_string())
}

fn enclosing_catch_vars(parsed: &ParsedFile, node: Node<'_>) -> FxHashSet<String> {
    let mut names = FxHashSet::default();
    for ancestor in ancestors(node) {
        let kind = parsed.kind_of(ancestor);
        if FUNCTION_KINDS.contains(&kind) {
            break;
        }
        if kind == "catch_clause"
            && let Some(name) = catch_param_name(parsed, ancestor)
        {
            names.insert(name);
        }
    }
    names
}

fn is_string_of_catch(parsed: &ParsedFile, sub: Node<'_>, catch_vars: &FxHashSet<String>) -> bool {
    if parsed.kind_of(sub) != "call_expression" || callee_of(&parsed.text, sub) != "String" {
        return false;
    }
    let first = child_by_field_id(sub, field_ids(parsed.language).arguments)
        .filter(|args| args.named_child_count() > 0)
        .and_then(|args| args.named_child(0));
    first.is_some_and(|first| parsed.kind_of(first) == "identifier" && catch_vars.contains(parsed.node_text(first)))
}

fn is_template_of_catch(parsed: &ParsedFile, sub: Node<'_>, catch_vars: &FxHashSet<String>) -> bool {
    parsed.kind_of(sub) == "template_substitution"
        && subtree_nodes(sub)
            .into_iter()
            .any(|node| parsed.kind_of(node) == "identifier" && catch_vars.contains(parsed.node_text(node)))
}

fn member_error_kind(
    parsed: &ParsedFile,
    sub: Node<'_>,
    vars: &FxHashSet<String>,
    is_5xx: bool,
) -> Option<&'static str> {
    if parsed.kind_of(sub) != "member_expression" {
        return None;
    }
    let object = parsed
        .text_of(child_by_field_id(sub, field_ids(parsed.language).object))
        .unwrap_or("");
    if !vars.contains(object) {
        return None;
    }
    let prop = parsed
        .text_of(child_by_field_id(sub, extra_fields(parsed.language).property))
        .unwrap_or("");
    (prop == "stack")
        .then_some("stack trace")
        .or_else(|| (is_5xx && prop == "message").then_some("raw error message"))
}

fn message_wrapper(parsed: &ParsedFile, sub: Node<'_>, catch_vars: &FxHashSet<String>) -> bool {
    is_string_of_catch(parsed, sub, catch_vars) || is_template_of_catch(parsed, sub, catch_vars)
}

fn exposed_error_kind(
    parsed: &ParsedFile,
    args: Node<'_>,
    vars: &FxHashSet<String>,
    is_5xx: bool,
) -> Option<&'static str> {
    let mut found = false;
    for sub in subtree_nodes(args) {
        let kind = member_error_kind(parsed, sub, vars, is_5xx);
        if kind == Some("stack trace") {
            return kind;
        }
        found |= kind.is_some() || (is_5xx && message_wrapper(parsed, sub, vars));
    }
    found.then_some("raw error message")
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
        let Some(args) = child_by_field_id(node, field_ids(parsed.language).arguments) else {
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
