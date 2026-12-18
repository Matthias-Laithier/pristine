use super::{
    BOOL_PROPS_ERROR_THRESHOLD, BOOL_PROPS_FIX, BOOL_PROPS_WARNING_THRESHOLD, BOOL_UNION_PARTS, CHECK_ID,
    FUNCTION_KINDS, Finding, FxHashMap, JSX_KINDS, MIN_NESTED_TERNARIES, Node, NodeMap, ParsedFile, SCRIPT_FN_KINDS,
    STATE_ERROR_THRESHOLD, STATE_FIX, STATE_WARNING_THRESHOLD, ScriptContext, Severity, TERNARY_FIX, USE_STATE_CALLEES,
    callee_text, check_finding, enclosing_body_function, named_children, non_comment_children, owned_nodes, text_of,
};
type StateCalls<'a> = (FxHashMap<usize, usize>, NodeMap<'a>, Vec<usize>);

fn state_calls<'a>(parsed: &'a ParsedFile) -> StateCalls<'a> {
    let mut counts = FxHashMap::default();
    let mut functions = FxHashMap::default();
    let mut order = Vec::new();
    for call in parsed.nodes_of(&["call_expression"]) {
        if !USE_STATE_CALLEES.contains(callee_text(parsed, call).as_ref()) {
            continue;
        }
        let Some(function) = enclosing_body_function(call) else {
            continue;
        };
        if !SCRIPT_FN_KINDS.contains(&function.kind()) {
            continue;
        }
        let id = function.id();
        let count = counts.entry(id).or_insert_with(|| {
            order.push(id);
            0
        });
        *count += 1;
        functions.insert(id, function);
    }
    (counts, functions, order)
}

pub(super) fn state_soup_findings<'a>(parsed: &'a ParsedFile, context: &ScriptContext<'a>) -> Vec<Finding> {
    let (counts, functions, order) = state_calls(parsed);
    order
        .into_iter()
        .filter_map(|id| {
            let count = *counts.get(&id)?;
            if count < STATE_WARNING_THRESHOLD {
                return None;
            }
            let function = *functions.get(&id)?;
            let label = context.scope_role(function, false).label?;
            let severity = if count >= STATE_ERROR_THRESHOLD {
                Severity::Error
            } else {
                Severity::Warning
            };
            Some(check_finding!(
                parsed,
                function,
                severity,
                format!("component or hook '{label}' has {count} useState calls; {STATE_FIX}")
            ))
        })
        .collect()
}
fn has_ternary_ancestor(node: Node<'_>) -> bool {
    let mut holder = node.parent();
    while let Some(current) = holder {
        if FUNCTION_KINDS.contains(&current.kind()) {
            return false;
        }
        if current.kind() == "ternary_expression" {
            return true;
        }
        holder = current.parent();
    }
    false
}

fn branch_has_jsx(branch: Option<Node<'_>>) -> bool {
    let Some(branch) = branch else {
        return false;
    };
    if FUNCTION_KINDS.contains(&branch.kind()) {
        return false;
    }
    JSX_KINDS.contains(&branch.kind())
        || owned_nodes(branch, FUNCTION_KINDS)
            .iter()
            .any(|node| JSX_KINDS.contains(&node.kind()))
}

pub(super) fn nested_jsx_ternary_findings(parsed: &ParsedFile) -> Vec<Finding> {
    let ternaries = parsed.nodes_of(&["ternary_expression"]);
    if ternaries.len() < MIN_NESTED_TERNARIES {
        return Vec::new();
    }
    let mut findings = Vec::new();
    for ternary in ternaries {
        if !has_ternary_ancestor(ternary) {
            continue;
        }
        let consequence = ternary.child_by_field_name("consequence");
        let alternative = ternary.child_by_field_name("alternative");
        if branch_has_jsx(consequence) || branch_has_jsx(alternative) {
            findings.push(check_finding!(
                parsed,
                ternary,
                Severity::Warning,
                format!("nested JSX ternary expression; {TERNARY_FIX}")
            ));
        }
    }
    findings
}
fn is_optional_boolean_prop(parsed: &ParsedFile, prop: Node<'_>) -> bool {
    let mut cursor = prop.walk();
    if !prop.children(&mut cursor).any(|child| child.kind() == "?") {
        return false;
    }
    let Some(annotation) = prop.child_by_field_name("type") else {
        return false;
    };
    if annotation.named_child_count() != 1 {
        return false;
    }
    let Some(ty) = annotation.named_child(0) else {
        return false;
    };
    if ty.kind() == "predefined_type" {
        return parsed.node_text(ty) == "boolean";
    }
    if ty.kind() != "union_type" {
        return false;
    }
    let parts: Vec<&str> = non_comment_children(ty)
        .into_iter()
        .map(|child| parsed.node_text(child))
        .collect();
    parts.contains(&"boolean") && parts.iter().all(|part| BOOL_UNION_PARTS.contains(*part))
}

type PropsTarget<'a> = (Node<'a>, &'a str, Node<'a>);

fn props_targets<'a>(parsed: &'a ParsedFile) -> Vec<PropsTarget<'a>> {
    let mut targets = Vec::new();
    for decl in parsed.nodes_of(&["interface_declaration"]) {
        let name = text_of(parsed, decl.child_by_field_name("name"));
        if name.ends_with("Props")
            && let Some(body) = decl.child_by_field_name("body")
        {
            targets.push((decl, name, body));
        }
    }
    for decl in parsed.nodes_of(&["type_alias_declaration"]) {
        let name = text_of(parsed, decl.child_by_field_name("name"));
        if !name.ends_with("Props") {
            continue;
        }
        if let Some(value) = decl.child_by_field_name("value")
            && value.kind() == "object_type"
        {
            targets.push((decl, name, value));
        }
    }
    targets
}

pub(super) fn boolean_props_findings(parsed: &ParsedFile) -> Vec<Finding> {
    let mut findings = Vec::new();
    for (decl, name, body) in props_targets(parsed) {
        let count = named_children(body)
            .into_iter()
            .filter(|child| child.kind() == "property_signature" && is_optional_boolean_prop(parsed, *child))
            .count();
        if count < BOOL_PROPS_WARNING_THRESHOLD {
            continue;
        }
        let severity = if count >= BOOL_PROPS_ERROR_THRESHOLD {
            Severity::Error
        } else {
            Severity::Warning
        };
        findings.push(check_finding!(
            parsed,
            decl,
            severity,
            format!("'{name}' declares {count} optional boolean props; {BOOL_PROPS_FIX}")
        ));
    }
    findings
}
