use tree_sitter::Node;

use super::{CHECK_ID, Clients, ScopeReads, read_findings};
use crate::checks::boundaries::execution_a::common::{self, enclosing_function, text, unwrapped};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::owned_nodes;
use crate::syntax::{FUNCTION_KINDS, ParsedFile, line_of, named_children};

const BODY_METHODS: &[&str] = &["json", "text", "arrayBuffer", "blob"];
const STATUS_PROPS: &[&str] = &["ok", "status"];
const FETCH_FIX: &str = "check 'response.ok' or 'response.status' before reading the response body";
const FETCH_CALLEES: &[&str] = &["fetch", "globalThis.fetch", "window.fetch"];
const UNWRAP_KINDS: &[&str] = &["parenthesized_expression", "await_expression"];

fn is_fetch_call(parsed: &ParsedFile, node: Option<Node<'_>>) -> bool {
    let Some(call) = unwrapped(node, UNWRAP_KINDS) else {
        return false;
    };
    call.kind() == "call_expression" && FETCH_CALLEES.contains(&common::callee(parsed, call).as_ref())
}

fn first_param_name(parsed: &ParsedFile, callback: Node<'_>) -> Option<String> {
    if let Some(param) = callback.child_by_field_name("parameter")
        && param.kind() == "identifier"
    {
        return Some(parsed.node_text(param).to_string());
    }
    let params = callback.child_by_field_name("parameters")?;
    let first = named_children(params).into_iter().next()?;
    if first.kind() == "identifier" {
        return Some(parsed.node_text(first).to_string());
    }
    let pattern = first.child_by_field_name("pattern")?;
    (pattern.kind() == "identifier").then(|| parsed.node_text(pattern).to_string())
}

fn callback_member(parsed: &ParsedFile, node: Node<'_>, param: &str) -> Option<(bool, usize, String)> {
    if node.kind() != "member_expression" {
        return None;
    }
    let prop = text(parsed, node.child_by_field_name("property"));
    let object = node.child_by_field_name("object")?;
    if object.kind() != "identifier" || parsed.node_text(object) != param {
        return None;
    }
    if STATUS_PROPS.contains(&prop) {
        return Some((true, 0, String::new()));
    }
    if !BODY_METHODS.contains(&prop) || !node.parent().is_some_and(|parent| parent.kind() == "call_expression") {
        return None;
    }
    Some((false, line_of(node), prop.to_string()))
}

fn then_fetch_finding(parsed: &ParsedFile, call: Node<'_>) -> Option<Finding> {
    let callback = call
        .child_by_field_name("arguments")
        .and_then(|arguments| named_children(arguments).first().copied())?;
    if !FUNCTION_KINDS.contains(&callback.kind()) {
        return None;
    }
    let param = first_param_name(parsed, callback)?;
    let mut first_read = None;
    for node in owned_nodes(callback, FUNCTION_KINDS) {
        let Some((status, line, method)) = callback_member(parsed, node, &param) else {
            continue;
        };
        if status {
            return None;
        }
        if first_read.is_none() {
            first_read = Some((line, method));
        }
    }
    let (line, method) = first_read?;
    Some(common::check_finding!(
        parsed,
        line,
        Severity::Error,
        format!("reads '{param}.{method}()' without checking '{param}.ok' or '{param}.status'; {FETCH_FIX}"),
    ))
}

fn inline_fetch_reads(parsed: &ParsedFile) -> Vec<Finding> {
    let mut findings = Vec::new();
    for call in parsed.nodes_of(&["call_expression"]) {
        let Some(function) = call.child_by_field_name("function") else {
            continue;
        };
        if function.kind() != "member_expression" {
            continue;
        }
        let member = text(parsed, function.child_by_field_name("property"));
        if (!BODY_METHODS.contains(&member) && member != "then")
            || !is_fetch_call(parsed, function.child_by_field_name("object"))
        {
            continue;
        }
        if BODY_METHODS.contains(&member) {
            findings.push(common::check_finding!(
                parsed,
                line_of(call),
                Severity::Error,
                format!("reads fetch response '.{member}()' without checking 'response.ok'; {FETCH_FIX}"),
            ));
        } else if let Some(finding) = then_fetch_finding(parsed, call) {
            findings.push(finding);
        }
    }
    findings
}

struct ReadState {
    root_id: usize,
    checked: Clients,
    reads: ScopeReads,
}

fn collect_member(parsed: &ParsedFile, node: Node<'_>, candidates: &Clients, state: &mut ReadState) {
    let prop = text(parsed, node.child_by_field_name("property"));
    let Some(object) = node.child_by_field_name("object") else {
        return;
    };
    if (!BODY_METHODS.contains(&prop) && !STATUS_PROPS.contains(&prop)) || object.kind() != "identifier" {
        return;
    }
    let scope = enclosing_function(node).map_or(state.root_id, |function| function.id());
    let name = parsed.node_text(object);
    if !candidates.get(&scope).is_some_and(|names| names.contains(name)) {
        return;
    }
    if STATUS_PROPS.contains(&prop) {
        state.checked.entry(scope).or_default().insert(name.to_string());
        return;
    }
    if !node.parent().is_some_and(|parent| parent.kind() == "call_expression") {
        return;
    }
    let reads = state.reads.entry(scope).or_default();
    if !reads.iter().any(|(known, _)| known == name) {
        reads.push((name.to_string(), (line_of(node), prop.to_string())));
    }
}

fn var_fetch_findings(parsed: &ParsedFile, candidates: &Clients) -> Vec<Finding> {
    let mut state = ReadState {
        root_id: parsed.root().id(),
        checked: Clients::default(),
        reads: ScopeReads::default(),
    };
    for node in parsed.nodes_of(&["member_expression"]) {
        collect_member(parsed, node, candidates, &mut state);
    }
    let mut findings = Vec::new();
    for (scope, reads) in state.reads {
        findings.extend(read_findings(parsed, &state.checked, scope, reads, |name, method| {
            format!("reads '{name}.{method}()' without checking '{name}.ok' or '{name}.status'; {FETCH_FIX}")
        }));
    }
    findings
}

fn variable_fetch_findings(parsed: &ParsedFile) -> Vec<Finding> {
    let root_id = parsed.root().id();
    let mut candidates = Clients::default();
    for node in parsed.nodes_of(&["variable_declarator"]) {
        let Some(target) = node.child_by_field_name("name") else {
            continue;
        };
        if target.kind() != "identifier" || !is_fetch_call(parsed, node.child_by_field_name("value")) {
            continue;
        }
        let scope = enclosing_function(node).map_or(root_id, |function| function.id());
        candidates
            .entry(scope)
            .or_default()
            .insert(parsed.node_text(target).to_string());
    }
    if candidates.is_empty() {
        return Vec::new();
    }
    var_fetch_findings(parsed, &candidates)
}

pub fn script_http_responses(parsed: &ParsedFile) -> Vec<Finding> {
    let mut findings = inline_fetch_reads(parsed);
    findings.extend(variable_fetch_findings(parsed));
    findings.sort_by_key(|finding| finding.line);
    findings
}
