use super::props::{bound_names, first_object_props, fn_local_patterns, pattern_names, refs};
use super::{
    FN_VALUE_KINDS, FUNCTION_KINDS, Finding, IDENT_KINDS, KEY_FIX, Names, Node, ParsedFile, Props, QUERY_CALLS,
    ScriptContext, Severity, WATERFALL_FIX, callee_text, owned, query_finding, scope_role, tail,
};
fn missing_key<'a>(parsed: &'a ParsedFile, call: Node<'a>, props: &Props<'a>, scoped: &Names<'a>) -> Option<Finding> {
    let key_node = props.get("queryKey").copied()?;
    let fn_node = props
        .get("queryFn")
        .copied()
        .filter(|node| FN_VALUE_KINDS.contains(&node.kind()))?;
    if IDENT_KINDS.contains(&key_node.kind()) {
        return None;
    }
    let excluded = pattern_names(parsed, &fn_local_patterns(fn_node));
    let key_refs = refs(parsed, key_node, false);
    let mut missing: Vec<&str> = refs(parsed, fn_node, true)
        .into_iter()
        .filter(|name| {
            scoped.contains(name)
                && !excluded.contains(name)
                && !name.chars().next().is_some_and(char::is_uppercase)
                && !key_refs.contains(name)
        })
        .collect();
    missing.sort_unstable();
    (!missing.is_empty()).then(|| {
        query_finding(
            parsed,
            call,
            Severity::Error,
            format!("queryFn uses {} missing from queryKey; {KEY_FIX}", missing.join(", ")),
        )
    })
}

struct QueryWalk<'a> {
    params: Names<'a>,
    declarations: Vec<(usize, Names<'a>)>,
    prior: Names<'a>,
    seen: usize,
    check_waterfall: bool,
}

impl<'a> QueryWalk<'a> {
    fn new(cx: &ScriptContext<'a>, function: Node<'a>, has_suspense: bool) -> Self {
        Self {
            params: pattern_names(
                cx.parsed,
                &[
                    function.child_by_field_name("parameter"),
                    function.child_by_field_name("parameters"),
                ],
            ),
            declarations: Vec::new(),
            prior: Names::default(),
            seen: 0,
            check_waterfall: has_suspense && scope_role(cx, function, false).identified(),
        }
    }

    fn scoped(&self, node: Node<'_>) -> Names<'a> {
        let mut scoped = self.params.clone();
        for (end_byte, names) in &self.declarations {
            if *end_byte < node.start_byte() {
                scoped.extend(names.iter().copied());
            }
        }
        scoped
    }

    fn record_declaration(&mut self, parsed: &'a ParsedFile, node: Node<'a>) {
        let value = node.child_by_field_name("value");
        let names = pattern_names(parsed, &[node.child_by_field_name("name")]);
        if value.is_none_or(|node| !FN_VALUE_KINDS.contains(&node.kind())) {
            self.declarations.push((node.end_byte(), names.clone()));
        }
        let track_prior = self.check_waterfall && self.seen > 0;
        if track_prior
            && let Some(value) = value
            && !self.prior.is_disjoint(&refs(parsed, value, false))
        {
            self.prior.extend(names);
        }
    }
}

fn record_query_call<'a>(
    cx: &ScriptContext<'a>,
    node: Node<'a>,
    call_tail: &str,
    walk: &mut QueryWalk<'a>,
) -> Vec<Finding> {
    let mut findings = Vec::new();
    if let Some(props) = first_object_props(cx.parsed, node)
        && let Some(found) = missing_key(cx.parsed, node, &props, &walk.scoped(node))
    {
        findings.push(found);
    }
    if walk.check_waterfall && call_tail == "useSuspenseQuery" {
        let argument_refs = node
            .child_by_field_name("arguments")
            .map(|args| refs(cx.parsed, args, false))
            .unwrap_or_default();
        if walk.seen > 0 && walk.prior.is_disjoint(&argument_refs) {
            findings.push(query_finding(
                cx.parsed,
                node,
                Severity::Warning,
                format!("independent serial useSuspenseQuery; {WATERFALL_FIX}"),
            ));
        }
        walk.seen += 1;
        walk.prior.extend(bound_names(cx.parsed, node));
    }
    findings
}

fn walk_query_call<'a>(cx: &ScriptContext<'a>, node: Node<'a>, walk: &mut QueryWalk<'a>) -> Vec<Finding> {
    let callee = callee_text(cx.parsed, node);
    let call_tail = tail(&callee);
    if QUERY_CALLS.contains(&call_tail) {
        return record_query_call(cx, node, call_tail, walk);
    }
    Vec::new()
}

pub(super) fn fn_findings<'a>(
    cx: &ScriptContext<'a>,
    function: Node<'a>,
    body: Node<'a>,
    has_suspense: bool,
) -> Vec<Finding> {
    if FUNCTION_KINDS.contains(&body.kind()) {
        return Vec::new();
    }
    let mut walk = QueryWalk::new(cx, function, has_suspense);
    let mut findings = Vec::new();
    for node in std::iter::once(body).chain(owned(body)) {
        match node.kind() {
            "variable_declarator" => walk.record_declaration(cx.parsed, node),
            "call_expression" => findings.extend(walk_query_call(cx, node, &mut walk)),
            _ => {}
        }
    }
    findings
}
