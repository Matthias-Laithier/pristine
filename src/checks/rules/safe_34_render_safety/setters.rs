use super::{
    Finding, FnMap, FxHashMap, Names, Node, ParsedFile, SETTER_FIX, ScriptContext, callee_text,
    enclosing_body_function, err, fn_role, named_children, text, unwrap_parens,
};
fn second_array_slot(pattern: Node<'_>) -> Option<Node<'_>> {
    let mut slot = 0usize;
    for index in 0..pattern.child_count() {
        let child = pattern.child(index)?;
        slot += usize::from(child.kind() == ",");
        if slot == 1 && child.is_named() && child.kind() != "comment" {
            return Some(child);
        }
    }
    None
}

fn setter_call<'a>(parsed: &'a ParsedFile, statement: Node<'a>, setters: &Names<'a>) -> Option<Finding> {
    if statement.kind() != "expression_statement" || statement.named_child_count() != 1 {
        return None;
    }
    let expression = unwrap_parens(statement.named_child(0)).filter(|node| node.kind() == "call_expression")?;
    let callee = callee_text(parsed, expression);
    setters.contains(callee.as_ref()).then(|| {
        err(
            parsed,
            expression,
            format!("unconditional '{callee}()' call in render body; {SETTER_FIX}"),
        )
    })
}

fn unconditional_setters<'a>(parsed: &'a ParsedFile, function: Node<'a>, setters: &Names<'a>) -> Vec<Finding> {
    let Some(body) = function
        .child_by_field_name("body")
        .filter(|body| body.kind() == "statement_block")
    else {
        return Vec::new();
    };
    named_children(body)
        .into_iter()
        .filter_map(|statement| setter_call(parsed, statement, setters))
        .collect()
}

fn setter_declaration<'a>(cx: &ScriptContext<'a>, declarator: Node<'a>) -> Option<(Node<'a>, &'a str)> {
    let parsed = cx.parsed;
    let slice = &parsed.bytes()[declarator.start_byte()..declarator.end_byte()];
    memchr::memmem::find(slice, b"useState")?;
    let pattern = declarator
        .child_by_field_name("name")
        .filter(|node| node.kind() == "array_pattern")?;
    let value = unwrap_parens(declarator.child_by_field_name("value"))?;
    if value.kind() != "call_expression"
        || !matches!(callee_text(parsed, value).as_ref(), "useState" | "React.useState")
    {
        return None;
    }
    let slot = second_array_slot(pattern).filter(|slot| slot.kind() == "identifier")?;
    let name = text(parsed, Some(slot));
    let function = enclosing_body_function(declarator)?;
    (!name.is_empty() && fn_role(cx, function).component).then_some((function, name))
}

pub(super) fn collect_setters<'a>(cx: &ScriptContext<'a>) -> (FnMap<'a>, FxHashMap<usize, Vec<Finding>>) {
    let mut functions = FnMap::default();
    let mut by_function: FxHashMap<usize, Names<'a>> = FxHashMap::default();
    for declarator in cx.parsed.nodes_of(&["variable_declarator"]) {
        if let Some((function, name)) = setter_declaration(cx, declarator) {
            by_function.entry(function.id()).or_default().insert(name);
            functions.insert(function.id(), function);
        }
    }
    let findings = by_function
        .iter()
        .filter_map(|(id, setters)| {
            let function = functions.get(id)?;
            let found = unconditional_setters(cx.parsed, *function, setters);
            (!found.is_empty()).then_some((*id, found))
        })
        .collect();
    (functions, findings)
}
