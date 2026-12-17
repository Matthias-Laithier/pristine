use tree_sitter::Node;

use super::super::common::{SCRIPT_FUNCTION_KINDS, callee_of, children, finding, unwrap_parens};
use super::CHECK_ID;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::{line_of, owned_nodes, returns_jsx};
use crate::syntax::{Language, ParsedFile};

const CALLBACK_KINDS: &[&str] = &["arrow_function", "function_expression"];
const MUTATING_ARRAY_METHODS: &[&str] = &["sort", "reverse"];
const COPY_SUFFIXES: &[&str] = &[".slice", ".concat", ".filter", ".map", ".flat", ".flatMap"];
const COPY_CALLS: &[&str] = &[
    "Array.from",
    "Object.keys",
    "Object.values",
    "Object.entries",
    "structuredClone",
];
const SORT_NO_CMP_MSG: &str =
    "sort() sorts lexicographically and mutates in place; pass a comparator and prefer toSorted()";
const REDUCE_SPREAD_MSG: &str = "spreading the accumulator in reduce() causes O(n^2) copying; mutate a fresh local accumulator or use Object.fromEntries/map";

fn is_jsx_language(parsed: &ParsedFile) -> bool {
    parsed.language == Language::Tsx
        || (parsed.language == Language::JavaScript
            && parsed.pure_path().extension().and_then(|ext| ext.to_str()) == Some("jsx"))
}

fn is_react_name(parsed: &ParsedFile, function: Node<'_>, name: &str) -> bool {
    if name.starts_with("use") && name.chars().count() > 3 && name.chars().nth(3).is_some_and(|ch| ch.is_uppercase()) {
        return true;
    }
    name.chars().next().is_some_and(|ch| ch.is_uppercase()) && (is_jsx_language(parsed) || returns_jsx(function))
}

fn enclosing_react_name<'text>(parsed: &'text ParsedFile, node: Node<'_>) -> Option<&'text str> {
    let mut parent = node.parent();
    while let Some(current) = parent {
        if SCRIPT_FUNCTION_KINDS.contains(&current.kind())
            && let Some(name) = parsed.script_function_name(current)
            && is_react_name(parsed, current, name)
        {
            return Some(name);
        }
        parent = current.parent();
    }
    None
}

fn is_fresh_copy(parsed: &ParsedFile, object: Node<'_>) -> bool {
    let target = unwrap_parens(object);
    if target.kind() == "array" {
        return true;
    }
    if target.kind() != "call_expression" {
        return false;
    }
    let callee = callee_of(parsed, target);
    COPY_CALLS.contains(&callee.as_ref()) || COPY_SUFFIXES.iter().any(|suffix| callee.ends_with(suffix))
}

fn is_object_keys_call(parsed: &ParsedFile, object: Node<'_>) -> bool {
    let target = unwrap_parens(object);
    target.kind() == "call_expression" && callee_of(parsed, target) == "Object.keys"
}

fn sort_and_reverse_findings(parsed: &ParsedFile) -> Vec<Finding> {
    let mut findings = Vec::new();
    if !parsed.text.contains("sort") && !parsed.text.contains("reverse") {
        return findings;
    }
    for call in parsed.nodes_of(&["call_expression"]) {
        let Some(function) = call.child_by_field_name("function") else {
            continue;
        };
        if function.kind() != "member_expression" {
            continue;
        }
        let method = function
            .child_by_field_name("property")
            .map(|node| parsed.node_text(node))
            .unwrap_or("");
        if !MUTATING_ARRAY_METHODS.contains(&method) {
            continue;
        }
        let arguments = call.child_by_field_name("arguments");
        let object = function.child_by_field_name("object");
        if method == "sort"
            && arguments.is_none_or(|args| args.named_child_count() == 0)
            && object.is_none_or(|obj| !is_object_keys_call(parsed, obj))
        {
            findings.push(finding(
                parsed,
                CHECK_ID,
                line_of(call),
                Severity::Error,
                SORT_NO_CMP_MSG,
            ));
            continue;
        }
        if object.is_none_or(|obj| is_fresh_copy(parsed, obj)) {
            continue;
        }
        if let Some(react_fn) = enclosing_react_name(parsed, call) {
            findings.push(finding(
                parsed,
                CHECK_ID,
                line_of(call),
                Severity::Warning,
                format!("mutating '{method}()' inside React component/hook '{react_fn}' mutates props or state in place; copy first or use toSorted()/toReversed()"),
            ));
        }
    }
    findings
}

fn first_param_name<'text>(parsed: &'text ParsedFile, callback: Node<'_>) -> Option<&'text str> {
    if let Some(parameters) = callback.child_by_field_name("parameters") {
        if parameters.named_child_count() == 0 {
            return None;
        }
        let first = parameters.named_child(0)?;
        if first.kind() == "identifier" {
            return Some(parsed.node_text(first));
        }
        let pattern = first.child_by_field_name("pattern")?;
        return (pattern.kind() == "identifier").then(|| parsed.node_text(pattern));
    }
    let parameter = callback.child_by_field_name("parameter")?;
    (parameter.kind() == "identifier").then(|| parsed.node_text(parameter))
}

fn spreads_acc(parsed: &ParsedFile, expression: Node<'_>, accumulator: &str) -> bool {
    let target = unwrap_parens(expression);
    if !matches!(target.kind(), "object" | "array") {
        return false;
    }
    children(target).into_iter().any(|child| {
        if child.kind() != "spread_element" || child.named_child_count() == 0 {
            return false;
        }
        child
            .named_child(0)
            .is_some_and(|inner| inner.kind() == "identifier" && parsed.node_text(inner) == accumulator)
    })
}

fn callback_spreads_acc(parsed: &ParsedFile, callback: Node<'_>, accumulator: &str) -> bool {
    let Some(body) = callback.child_by_field_name("body") else {
        return false;
    };
    if body.kind() != "statement_block" {
        return spreads_acc(parsed, body, accumulator);
    }
    owned_nodes(body, SCRIPT_FUNCTION_KINDS).into_iter().any(|node| {
        node.kind() == "return_statement"
            && node.named_child_count() > 0
            && node
                .named_child(0)
                .is_some_and(|expression| spreads_acc(parsed, expression, accumulator))
    })
}

fn reduce_findings(parsed: &ParsedFile) -> Vec<Finding> {
    let mut findings = Vec::new();
    if !parsed.text.contains("reduce") || !parsed.text.contains("...") {
        return findings;
    }
    for call in parsed.nodes_of(&["call_expression"]) {
        let Some(function) = call.child_by_field_name("function") else {
            continue;
        };
        if function.kind() != "member_expression"
            || function
                .child_by_field_name("property")
                .map(|node| parsed.node_text(node))
                != Some("reduce")
        {
            continue;
        }
        let Some(arguments) = call.child_by_field_name("arguments") else {
            continue;
        };
        if arguments.named_child_count() == 0 {
            continue;
        }
        let Some(first) = arguments.named_child(0) else {
            continue;
        };
        let callback = unwrap_parens(first);
        if !CALLBACK_KINDS.contains(&callback.kind()) {
            continue;
        }
        if let Some(accumulator) = first_param_name(parsed, callback)
            && callback_spreads_acc(parsed, callback, accumulator)
        {
            findings.push(finding(
                parsed,
                CHECK_ID,
                line_of(call),
                Severity::Error,
                REDUCE_SPREAD_MSG,
            ));
        }
    }
    findings
}

pub(super) fn array_findings(parsed: &ParsedFile) -> Vec<Finding> {
    let mut findings = sort_and_reverse_findings(parsed);
    findings.extend(reduce_findings(parsed));
    findings
}
