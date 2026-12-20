use super::state::{inside_component, is_component};
use super::{
    Finding, FxHashSet, IMPERATIVE_DOM_MSG, JSX_MAP_MSG, MIN_JSX_MAP_PROPS, Node, ParsedFile, ScriptContext, Severity,
    agent_finding, callee_text, enclosing_body_function, jsx_prop_count, outer_nodes, parent_member_call, text,
    unwrap_parens,
};
use rustc_hash::FxHashMap;
fn is_dynamic_index(subscript: Node<'_>) -> bool {
    unwrap_parens(subscript.child_by_field_name("index"))
        .is_some_and(|index| !matches!(index.kind(), "string" | "number"))
}

fn immediately_indexed(object: Node<'_>) -> bool {
    let current = outer_nodes(object, &["parenthesized_expression"]);
    current.parent().is_some_and(|parent| {
        parent.kind() == "subscript_expression"
            && parent.child_by_field_name("object") == Some(current)
            && is_dynamic_index(parent)
    })
}

fn assigned_map_name<'a>(parsed: &'a ParsedFile, object: Node<'a>) -> &'a str {
    let current = outer_nodes(object, &["parenthesized_expression"]);
    let Some(parent) = current.parent() else {
        return "";
    };
    if parent.kind() != "variable_declarator" || parent.child_by_field_name("value") != Some(current) {
        return "";
    }
    let target = parent.child_by_field_name("name");
    if target.is_some_and(|node| node.kind() == "identifier") {
        text(parsed, target)
    } else {
        ""
    }
}

type LocalMaps<'a> = FxHashMap<(usize, &'a str), Node<'a>>;

fn collect_map_object<'a>(cx: &ScriptContext<'a>, object: Node<'a>, maps: &mut LocalMaps<'a>) -> Option<Finding> {
    let parsed = cx.parsed;
    if jsx_prop_count(object) < MIN_JSX_MAP_PROPS {
        return None;
    }
    let function = enclosing_body_function(object)?;
    if !is_component(cx, function) {
        return None;
    }
    if immediately_indexed(object) {
        return Some(agent_finding(parsed, object, Severity::Warning, JSX_MAP_MSG));
    }
    let name = assigned_map_name(parsed, object);
    if !name.is_empty() {
        maps.insert((function.id(), name), object);
    }
    None
}

fn local_map_findings<'a>(cx: &ScriptContext<'a>) -> (LocalMaps<'a>, Vec<Finding>) {
    let mut maps = LocalMaps::default();
    let mut findings = Vec::new();
    for object in cx.parsed.nodes_of(&["object"]) {
        if let Some(finding) = collect_map_object(cx, object, &mut maps) {
            findings.push(finding);
        }
    }
    (maps, findings)
}

fn indexed_map_finding<'a>(
    cx: &ScriptContext<'a>,
    subscript: Node<'a>,
    maps: &LocalMaps<'a>,
    flagged: &mut FxHashSet<usize>,
) -> Option<Finding> {
    let parsed = cx.parsed;
    let target = unwrap_parens(subscript.child_by_field_name("object")).filter(|node| node.kind() == "identifier")?;
    if !is_dynamic_index(subscript) {
        return None;
    }
    let function = enclosing_body_function(subscript)?;
    let key = (function.id(), text(parsed, Some(target)));
    let object = maps.get(&key).copied()?;
    flagged
        .insert(object.id())
        .then(|| agent_finding(parsed, object, Severity::Warning, JSX_MAP_MSG))
}

pub(super) fn jsx_map_findings<'a>(cx: &ScriptContext<'a>) -> Vec<Finding> {
    let (maps, mut findings) = local_map_findings(cx);
    if maps.is_empty() {
        return findings;
    }
    let mut flagged = FxHashSet::default();
    findings.extend(
        cx.parsed
            .nodes_of(&["subscript_expression"])
            .into_iter()
            .filter_map(|subscript| indexed_map_finding(cx, subscript, &maps, &mut flagged)),
    );
    findings
}
fn is_focus_call(parsed: &ParsedFile, call: Node<'_>) -> bool {
    parent_member_call(call, &["parenthesized_expression", "non_null_expression"])
        .is_some_and(|(member, _)| text(parsed, member.child_by_field_name("property")) == "focus")
}

fn dom_call_severity(parsed: &ParsedFile, call: Node<'_>) -> Option<Severity> {
    let callee = callee_text(parsed, call);
    if callee == "document.body.appendChild" {
        return Some(Severity::Error);
    }
    if !matches!(
        callee.as_ref(),
        "document.getElementById" | "document.querySelector" | "document.querySelectorAll"
    ) {
        return None;
    }
    if callee == "document.getElementById" && is_focus_call(parsed, call) {
        return None;
    }
    Some(Severity::Warning)
}

fn dom_call_finding<'a>(cx: &ScriptContext<'a>, call: Node<'a>) -> Option<Finding> {
    let severity = dom_call_severity(cx.parsed, call)?;
    inside_component(cx, call).then(|| agent_finding(cx.parsed, call, severity, IMPERATIVE_DOM_MSG))
}

fn inner_html_finding<'a>(cx: &ScriptContext<'a>, assignment: Node<'a>) -> Option<Finding> {
    let left = assignment.child_by_field_name("left")?;
    if left.kind() != "member_expression" || text(cx.parsed, left.child_by_field_name("property")) != "innerHTML" {
        return None;
    }
    inside_component(cx, assignment).then(|| agent_finding(cx.parsed, assignment, Severity::Error, IMPERATIVE_DOM_MSG))
}

pub(super) fn imperative_dom_findings<'a>(cx: &ScriptContext<'a>) -> Vec<Finding> {
    let parsed = cx.parsed;
    let mut findings: Vec<Finding> = parsed
        .nodes_of(&["call_expression"])
        .into_iter()
        .filter_map(|call| dom_call_finding(cx, call))
        .collect();
    if parsed.text.contains("innerHTML") {
        findings.extend(
            parsed
                .nodes_of(&["assignment_expression", "augmented_assignment_expression"])
                .into_iter()
                .filter_map(|assignment| inner_html_finding(cx, assignment)),
        );
    }
    findings
}
