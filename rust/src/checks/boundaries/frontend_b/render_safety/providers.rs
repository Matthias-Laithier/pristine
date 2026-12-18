use super::{
    CHECK_ID, CREATE_CONTEXT_CALLEES, Finding, FxHashMap, Names, Node, PROVIDER_FIX, ParsedFile, SCRIPT_FN_KINDS,
    ScriptContext, Severity, UNSTABLE_KINDS, assigned_call_names, enclosing_body_function, err, finding, fn_role,
    jsx_attr, named_children, tag_name, text, unwrap_parens,
};
fn unstable_declarator<'a>(
    parsed: &'a ParsedFile,
    declarator: Node<'a>,
    function: Node<'a>,
    lo: usize,
    hi: usize,
) -> Option<&'a str> {
    if declarator.start_byte() < lo
        || declarator.end_byte() > hi
        || enclosing_body_function(declarator) != Some(function)
    {
        return None;
    }
    let target = declarator
        .child_by_field_name("name")
        .filter(|node| node.kind() == "identifier")?;
    let value = unwrap_parens(declarator.child_by_field_name("value"))?;
    UNSTABLE_KINDS
        .contains(value.kind())
        .then(|| text(parsed, Some(target)))
}

fn unstable_locals<'a>(parsed: &'a ParsedFile, function: Node<'a>) -> Names<'a> {
    let mut names = Names::default();
    let Some(body) = function.child_by_field_name("body") else {
        return names;
    };
    if body.kind() == "statement_block" {
        names.extend(
            named_children(body)
                .into_iter()
                .filter(|statement| statement.kind() == "function_declaration")
                .map(|statement| text(parsed, statement.child_by_field_name("name"))),
        );
    }
    let (lo, hi) = (body.start_byte(), body.end_byte());
    names.extend(
        parsed
            .nodes_of(&["variable_declarator"])
            .into_iter()
            .filter_map(|declarator| unstable_declarator(parsed, declarator, function, lo, hi)),
    );
    names.retain(|name| !name.is_empty());
    names
}

fn owning_render_fn<'a>(cx: &ScriptContext<'a>, element: Node<'a>) -> Option<Node<'a>> {
    let mut holder = element.parent();
    while let Some(current) = holder {
        if SCRIPT_FN_KINDS.contains(&current.kind()) && fn_role(cx, current).identified() {
            return Some(current);
        }
        holder = current.parent();
    }
    None
}

fn is_unstable_expr<'a>(
    parsed: &'a ParsedFile,
    expression: Node<'a>,
    owner: Node<'a>,
    cache: &mut FxHashMap<usize, Names<'a>>,
) -> bool {
    if expression.kind() != "identifier" {
        return UNSTABLE_KINDS.contains(expression.kind());
    }
    let locals = cache
        .entry(owner.id())
        .or_insert_with(|| unstable_locals(parsed, owner));
    locals.contains(text(parsed, Some(expression)))
}

fn provider_finding<'a>(
    cx: &ScriptContext<'a>,
    element: Node<'a>,
    contexts: &Names<'a>,
    cache: &mut FxHashMap<usize, Names<'a>>,
) -> Option<Finding> {
    let parsed = cx.parsed;
    let tag = tag_name(parsed, element);
    if !tag.ends_with(".Provider") && !contexts.contains(tag) {
        return None;
    }
    let attr = jsx_attr(parsed, element, "value")
        .filter(|attr| attr.kind() == "jsx_expression" && attr.named_child_count() == 1)?;
    let expression = unwrap_parens(attr.named_child(0))?;
    let owner = owning_render_fn(cx, element)?;
    is_unstable_expr(parsed, expression, owner, cache).then(|| {
        err(
            parsed,
            element,
            format!("unstable value passed to '{tag}'; {PROVIDER_FIX}"),
        )
    })
}

pub(super) fn provider_findings<'a>(cx: &ScriptContext<'a>) -> Vec<Finding> {
    let parsed = cx.parsed;
    let contexts = if parsed.text.contains("createContext") {
        assigned_call_names(parsed, CREATE_CONTEXT_CALLEES, true)
    } else {
        Names::default()
    };
    let mut cache = FxHashMap::default();
    cx.jsx_openings()
        .iter()
        .filter_map(|element| provider_finding(cx, *element, &contexts, &mut cache))
        .collect()
}
fn length_leak_finding(parsed: &ParsedFile, expression: Node<'_>) -> Option<Finding> {
    if expression.named_child_count() != 1
        || expression
            .parent()
            .is_some_and(|parent| parent.kind() == "jsx_attribute")
    {
        return None;
    }
    let inner = unwrap_parens(expression.named_child(0))?;
    if inner.kind() != "binary_expression" || text(parsed, inner.child_by_field_name("operator")) != "&&" {
        return None;
    }
    let left = unwrap_parens(inner.child_by_field_name("left"))?;
    if left.kind() != "member_expression" || text(parsed, left.child_by_field_name("property")) != "length" {
        return None;
    }
    let value = text(parsed, Some(left));
    let value = if value.is_empty() { "items.length" } else { value };
    Some(finding(
        parsed,
        expression,
        CHECK_ID,
        Severity::Warning,
        format!("JSX '{value} && ...' renders literal '0' when empty; write '{value} > 0 && ...' or use a ternary"),
    ))
}

pub(super) fn length_leak_findings(parsed: &ParsedFile) -> Vec<Finding> {
    if !parsed.text.contains(".length") || !parsed.text.contains("&&") {
        return Vec::new();
    }
    parsed
        .nodes_of(&["jsx_expression"])
        .into_iter()
        .filter_map(|expression| length_leak_finding(parsed, expression))
        .collect()
}
