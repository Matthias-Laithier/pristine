use super::{
    Finding, FxHashSet, LOADING_STATE_NAMES, MUTATION_STATE_MSG, Node, ParsedFile, QUERY_HOOKS, QUERY_LOADING_NAMES,
    QUERY_STATE_MSG, SCRIPT_FN_KINDS, ScriptContext, Severity, USE_STATE_CALLEES, agent_finding, callee_text,
    enclosing_body_function, non_comment_children, scope_role, tail, text, unwrap_parens,
};
pub(super) fn is_component<'a>(cx: &ScriptContext<'a>, function: Node<'a>) -> bool {
    SCRIPT_FN_KINDS.contains(&function.kind()) && scope_role(cx, function, true).component
}

pub(super) fn inside_component<'a>(cx: &ScriptContext<'a>, node: Node<'a>) -> bool {
    cx.enclosing_role(node, true, |role| role.component).is_some()
}

fn state_value<'a>(parsed: &ParsedFile, declarator: Node<'a>) -> Option<Node<'a>> {
    let value =
        unwrap_parens(declarator.child_by_field_name("value")).filter(|node| node.kind() == "call_expression")?;
    USE_STATE_CALLEES
        .contains(&callee_text(parsed, value).as_ref())
        .then_some(value)
}

fn false_state_name<'a>(parsed: &'a ParsedFile, declarator: Node<'a>) -> &'a str {
    let Some(pattern) = declarator
        .child_by_field_name("name")
        .filter(|node| node.kind() == "array_pattern")
    else {
        return "";
    };
    let Some(value) = state_value(parsed, declarator) else {
        return "";
    };
    let slots = non_comment_children(pattern);
    let name = slots
        .first()
        .filter(|node| node.kind() == "identifier")
        .map(|node| text(parsed, Some(*node)))
        .unwrap_or("");
    let args = value
        .child_by_field_name("arguments")
        .map(non_comment_children)
        .unwrap_or_default();
    if !name.is_empty() && args.first().is_some_and(|node| node.kind() == "false") {
        name
    } else {
        ""
    }
}

type HookFunctions = (FxHashSet<usize>, FxHashSet<usize>);

fn hook_function_sets<'a>(cx: &ScriptContext<'a>) -> HookFunctions {
    let mut mutation = FxHashSet::default();
    let mut query = FxHashSet::default();
    for call in cx.parsed.nodes_of(&["call_expression"]) {
        let callee = callee_text(cx.parsed, call);
        let call_tail = tail(&callee);
        if call_tail != "useMutation" && !QUERY_HOOKS.contains(&call_tail) {
            continue;
        }
        let Some(function) = enclosing_body_function(call) else {
            continue;
        };
        if !scope_role(cx, function, false).identified() {
            continue;
        }
        if call_tail == "useMutation" {
            mutation.insert(function.id());
        } else {
            query.insert(function.id());
        }
    }
    (mutation, query)
}

fn duplicated_state_finding<'a>(
    cx: &ScriptContext<'a>,
    declarator: Node<'a>,
    mutation: &FxHashSet<usize>,
    query: &FxHashSet<usize>,
) -> Option<Finding> {
    let parsed = cx.parsed;
    let name = false_state_name(parsed, declarator);
    if name.is_empty() {
        return None;
    }
    let function = enclosing_body_function(declarator)?;
    let message = if mutation.contains(&function.id()) && LOADING_STATE_NAMES.contains(name) {
        MUTATION_STATE_MSG
    } else if query.contains(&function.id()) && QUERY_LOADING_NAMES.contains(&name) {
        QUERY_STATE_MSG
    } else {
        return None;
    };
    Some(agent_finding(
        parsed,
        declarator,
        Severity::Warning,
        format!("'{name}': {message}"),
    ))
}

pub(super) fn mutation_state_findings<'a>(cx: &ScriptContext<'a>) -> Vec<Finding> {
    let (mutation, query) = hook_function_sets(cx);
    if mutation.is_empty() && query.is_empty() {
        return Vec::new();
    }
    cx.parsed
        .nodes_of(&["variable_declarator"])
        .into_iter()
        .filter_map(|declarator| duplicated_state_finding(cx, declarator, &mutation, &query))
        .collect()
}
