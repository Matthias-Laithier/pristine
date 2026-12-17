//! Script HTTP response status checks.

use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use super::super::common::{self, enclosing_function, text};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::owned_nodes;
use crate::syntax::{FUNCTION_KINDS, ParsedFile, line_of, named_children};

const CHECK_ID: &str = "SAFE-17";
const BODY_METHODS: &[&str] = &["json", "text", "arrayBuffer", "blob"];
const STATUS_PROPS: &[&str] = &["ok", "status"];
const FETCH_CALLEES: &[&str] = &["fetch", "globalThis.fetch", "window.fetch"];
type ScopeReads = FxHashMap<usize, Vec<(String, (usize, String))>>;
const FETCH_FIX: &str = "check 'response.ok' or 'response.status' before reading the response body";

fn unwrap(mut node: Option<Node<'_>>) -> Option<Node<'_>> {
    while let Some(current) = node {
        if !matches!(current.kind(), "parenthesized_expression" | "await_expression") {
            return Some(current);
        }
        node = named_children(current).first().copied();
    }
    None
}

fn is_fetch_call(parsed: &ParsedFile, node: Option<Node<'_>>) -> bool {
    let Some(call) = unwrap(node) else {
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

fn then_fetch_finding(parsed: &ParsedFile, call: Node<'_>) -> Option<Finding> {
    let callback = call
        .child_by_field_name("arguments")
        .and_then(|arguments| named_children(arguments).first().copied())?;
    if !FUNCTION_KINDS.contains(&callback.kind()) {
        return None;
    }
    let param = first_param_name(parsed, callback)?;
    let mut first_read: Option<(usize, String)> = None;
    for node in owned_nodes(callback, FUNCTION_KINDS) {
        if node.kind() != "member_expression" {
            continue;
        }
        let prop = text(parsed, node.child_by_field_name("property"));
        let Some(object) = node.child_by_field_name("object") else {
            continue;
        };
        if !BODY_METHODS.contains(&prop) && !STATUS_PROPS.contains(&prop) {
            continue;
        }
        if object.kind() != "identifier" || parsed.node_text(object) != param {
            continue;
        }
        if STATUS_PROPS.contains(&prop) {
            return None;
        }
        if first_read.is_none() && node.parent().is_some_and(|parent| parent.kind() == "call_expression") {
            first_read = Some((line_of(node), prop.to_string()));
        }
    }
    let (line, method) = first_read?;
    Some(common::finding(
        parsed,
        CHECK_ID,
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
            findings.push(common::finding(
                parsed,
                CHECK_ID,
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

fn var_fetch_findings(parsed: &ParsedFile, candidates_by_scope: &FxHashMap<usize, FxHashSet<String>>) -> Vec<Finding> {
    let root_id = parsed.root().id();
    let mut checked: FxHashMap<usize, FxHashSet<String>> = FxHashMap::default();
    let mut reads: ScopeReads = FxHashMap::default();
    for node in parsed.nodes_of(&["member_expression"]) {
        let prop = text(parsed, node.child_by_field_name("property"));
        let Some(object) = node.child_by_field_name("object") else {
            continue;
        };
        if (!BODY_METHODS.contains(&prop) && !STATUS_PROPS.contains(&prop)) || object.kind() != "identifier" {
            continue;
        }
        let scope = enclosing_function(node).map_or(root_id, |function| function.id());
        let name = parsed.node_text(object);
        if !candidates_by_scope
            .get(&scope)
            .is_some_and(|names| names.contains(name))
        {
            continue;
        }
        if STATUS_PROPS.contains(&prop) {
            checked.entry(scope).or_default().insert(name.to_string());
        } else if node.parent().is_some_and(|parent| parent.kind() == "call_expression") {
            let scope_reads = reads.entry(scope).or_default();
            if !scope_reads.iter().any(|(known, _)| known == name) {
                scope_reads.push((name.to_string(), (line_of(node), prop.to_string())));
            }
        }
    }
    let mut findings = Vec::new();
    for (scope, mut scope_reads) in reads {
        scope_reads.sort_by(|left, right| left.0.cmp(&right.0));
        for (name, (line, method)) in scope_reads {
            if checked.get(&scope).is_some_and(|names| names.contains(&name)) {
                continue;
            }
            findings.push(common::finding(
                parsed,
                CHECK_ID,
                line,
                Severity::Error,
                format!("reads '{name}.{method}()' without checking '{name}.ok' or '{name}.status'; {FETCH_FIX}"),
            ));
        }
    }
    findings
}

pub fn script_http_responses(parsed: &ParsedFile) -> Vec<Finding> {
    let mut findings = inline_fetch_reads(parsed);
    let root_id = parsed.root().id();
    let mut candidates: FxHashMap<usize, FxHashSet<String>> = FxHashMap::default();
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
    if !candidates.is_empty() {
        findings.extend(var_fetch_findings(parsed, &candidates));
    }
    findings.sort_by_key(|finding| finding.line);
    findings
}
