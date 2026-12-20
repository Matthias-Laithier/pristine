use super::{
    ALLOC_FIX, BodyFindings, CALL_ALLOC_TOKENS, CALL_ALLOCATION_CALLEES, EFFECT_FIX, FETCH_CALLEES, FnMap, FxHashMap,
    INSERTION_CALLEES, INSERTION_FIX, NEW_ALLOCATION_CTORS, NEW_TOKENS, Node, ParsedFile, SIDE_EFFECT_CALLEES,
    SIDE_EFFECT_TOKENS, ScriptContext, callee_text, compact_text, enclosing_body_function, err, fn_role, is_async,
};
fn is_side_effect(callee: &str) -> bool {
    FETCH_CALLEES.contains(&callee)
        || SIDE_EFFECT_CALLEES.contains(callee)
        || callee.ends_with(".mutate")
        || callee.ends_with(".mutateAsync")
}

struct BodyHit<'a> {
    node: Node<'a>,
    message: String,
    component_only: bool,
    is_fetch: bool,
}

fn new_allocation_hit<'a>(parsed: &'a ParsedFile, node: Node<'a>) -> Option<BodyHit<'a>> {
    let ctor = compact_text(parsed, node.child_by_field_name("constructor"));
    NEW_ALLOCATION_CTORS.contains(ctor.as_ref()).then(|| BodyHit {
        node,
        message: format!("allocates 'new {ctor}()' during render; {ALLOC_FIX}"),
        component_only: false,
        is_fetch: false,
    })
}

fn new_allocation_hits<'a>(parsed: &'a ParsedFile) -> Vec<BodyHit<'a>> {
    if !parsed.text.contains("new") || !NEW_TOKENS.iter().any(|token| parsed.text.contains(token)) {
        return Vec::new();
    }
    parsed
        .nodes_of(&["new_expression"])
        .into_iter()
        .filter_map(|node| new_allocation_hit(parsed, node))
        .collect()
}

fn call_hit<'a>(parsed: &'a ParsedFile, node: Node<'a>, alloc: bool, fx: bool) -> Option<BodyHit<'a>> {
    let func = node.child_by_field_name("function")?;
    let func_bytes = &parsed.bytes()[func.start_byte()..func.end_byte()];
    let may_alloc = alloc && super::CALL_ALLOC_AC.as_ref().is_none_or(|ac| ac.is_match(func_bytes));
    let may_fx = fx && super::SIDE_EFFECT_AC.as_ref().is_none_or(|ac| ac.is_match(func_bytes));
    if !may_alloc && !may_fx {
        return None;
    }
    let callee = callee_text(parsed, node);
    let (message, component_only) = if may_alloc && CALL_ALLOCATION_CALLEES.contains(callee.as_ref()) {
        (format!("calls '{callee}()' during render; {ALLOC_FIX}"), false)
    } else if may_alloc && INSERTION_CALLEES.contains(&callee.as_ref()) {
        (format!("calls '{callee}'; {INSERTION_FIX}"), false)
    } else if may_fx && is_side_effect(callee.as_ref()) {
        (
            format!("runs side effect '{callee}()' during render; {EFFECT_FIX}"),
            true,
        )
    } else {
        return None;
    };
    Some(BodyHit {
        node,
        message,
        component_only,
        is_fetch: FETCH_CALLEES.contains(&callee.as_ref()),
    })
}

fn call_hits<'a>(parsed: &'a ParsedFile, has_jsx: bool) -> Vec<BodyHit<'a>> {
    let alloc = CALL_ALLOC_TOKENS.iter().any(|token| parsed.text.contains(token));
    let fx = has_jsx && SIDE_EFFECT_TOKENS.iter().any(|token| parsed.text.contains(token));
    if !alloc && !fx {
        return Vec::new();
    }
    parsed
        .nodes_of(&["call_expression"])
        .into_iter()
        .filter_map(|node| call_hit(parsed, node, alloc, fx))
        .collect()
}

fn title_hit<'a>(parsed: &'a ParsedFile, node: Node<'a>) -> Option<BodyHit<'a>> {
    let left = compact_text(parsed, node.child_by_field_name("left"));
    (left == "document.title").then(|| BodyHit {
        node,
        message: format!("mutates 'document.title' during render; {EFFECT_FIX}"),
        component_only: true,
        is_fetch: false,
    })
}

fn title_hits<'a>(parsed: &'a ParsedFile, has_jsx: bool) -> Vec<BodyHit<'a>> {
    if !has_jsx || !parsed.text.contains("document") || !parsed.text.contains("title") {
        return Vec::new();
    }
    parsed
        .nodes_of(&["assignment_expression", "augmented_assignment_expression"])
        .into_iter()
        .filter_map(|node| title_hit(parsed, node))
        .collect()
}

fn body_hits<'a>(parsed: &'a ParsedFile, has_jsx: bool) -> Vec<BodyHit<'a>> {
    let mut hits = new_allocation_hits(parsed);
    hits.extend(call_hits(parsed, has_jsx));
    hits.extend(title_hits(parsed, has_jsx));
    hits
}

pub(super) fn collect_body_findings<'a>(cx: &ScriptContext<'a>, has_jsx: bool) -> (FnMap<'a>, BodyFindings) {
    let parsed = cx.parsed;
    let mut functions = FxHashMap::default();
    let mut by_function: BodyFindings = FxHashMap::default();
    for hit in body_hits(parsed, has_jsx) {
        let Some(function) = enclosing_body_function(hit.node) else {
            continue;
        };
        if hit.is_fetch && is_async(function) {
            continue;
        }
        let role = fn_role(cx, function);
        if role.component || (role.hook && !hit.component_only) {
            functions.insert(function.id(), function);
            by_function
                .entry(function.id())
                .or_default()
                .push((hit.node.start_byte(), err(parsed, hit.node, hit.message)));
        }
    }
    (functions, by_function)
}
