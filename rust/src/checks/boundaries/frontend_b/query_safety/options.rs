use super::props::object_props;
use super::{
    CALLBACK_FIX, FETCH_CALLEES, FN_VALUE_KINDS, Finding, FxHashMap, INVALIDATE_FIX, Node, ParsedFile, Props,
    SIGNAL_FIX, Severity, VOID_QUERY_FN_MSG, arguments, callee_text, compact_text, has_unknown_argument,
    named_children, non_comment_children, owned, query_finding, subtree, text,
};
fn is_broad_query_key(parsed: &ParsedFile, props: &Props<'_>) -> bool {
    let Some(key) = props.get("queryKey").copied() else {
        return true;
    };
    if text(parsed, Some(key)) == "undefined" {
        return true;
    }
    key.kind() == "array"
        && non_comment_children(key).is_empty()
        && props.get("exact").is_none_or(|exact| exact.kind() != "true")
}

fn invalidate_message(args_len: usize) -> String {
    if args_len == 0 {
        format!("invalidateQueries() called without filters; {INVALIDATE_FIX}")
    } else {
        format!("invalidateQueries() lacks queryKey or predicate; {INVALIDATE_FIX}")
    }
}

pub(super) fn invalidate_finding<'a>(parsed: &'a ParsedFile, call: Node<'a>) -> Option<Finding> {
    let args = arguments(call);
    let (props, spread) = match args.first() {
        Some(first) if first.kind() == "object" => object_props(parsed, *first),
        Some(_) => (FxHashMap::default(), true),
        None => return Some(query_finding(parsed, call, Severity::Error, invalidate_message(0))),
    };
    let has_predicate = props
        .get("predicate")
        .is_some_and(|predicate| text(parsed, Some(*predicate)) != "undefined");
    let broad = !spread && !has_predicate && is_broad_query_key(parsed, &props);
    broad.then(|| query_finding(parsed, call, Severity::Error, invalidate_message(1)))
}

fn init_has_signal(parsed: &ParsedFile, init: Node<'_>) -> bool {
    if init.kind() != "object" {
        return true;
    }
    let (props, spread) = object_props(parsed, init);
    spread
        || props
            .get("signal")
            .is_some_and(|signal| text(parsed, Some(*signal)) != "undefined")
}

fn request_has_signal(parsed: &ParsedFile, argument: Node<'_>) -> bool {
    if argument.kind() != "new_expression" {
        return false;
    }
    let ctor = compact_text(parsed, argument.child_by_field_name("constructor"));
    if !matches!(ctor.as_ref(), "Request" | "window.Request" | "globalThis.Request") {
        return false;
    }
    let args = arguments(argument);
    has_unknown_argument(&args) || (args.len() >= 2 && init_has_signal(parsed, args[1]))
}

fn query_fetch_findings(parsed: &ParsedFile, function: Node<'_>) -> Vec<Finding> {
    let mut findings = Vec::new();
    for call in subtree(function)
        .into_iter()
        .filter(|node| node.kind() == "call_expression")
    {
        if !FETCH_CALLEES.contains(&callee_text(parsed, call).as_ref()) {
            continue;
        }
        let args = arguments(call);
        if has_unknown_argument(&args) {
            continue;
        }
        let has_signal = match args.len() {
            0 => false,
            1 => request_has_signal(parsed, args[0]),
            _ => init_has_signal(parsed, args[1]),
        };
        if !has_signal {
            findings.push(query_finding(
                parsed,
                call,
                Severity::Warning,
                format!("fetch() in queryFn omits AbortSignal; {SIGNAL_FIX}"),
            ));
        }
    }
    findings
}

fn deprecated_callback_findings(parsed: &ParsedFile, props: &Props<'_>) -> Vec<Finding> {
    let mut findings = Vec::new();
    for name in ["onSuccess", "onError", "onSettled", "cacheTime"] {
        let Some(value) = props.get(name).copied() else {
            continue;
        };
        let target = value.parent().filter(|parent| parent.kind() == "pair").unwrap_or(value);
        let message = if name == "cacheTime" {
            "'cacheTime' was renamed to 'gcTime' in TanStack Query v5; replace cacheTime with gcTime".to_string()
        } else {
            format!("'{name}' is removed; {CALLBACK_FIX}")
        };
        findings.push(query_finding(parsed, target, Severity::Error, message));
    }
    findings
}

fn void_query_fn_finding(parsed: &ParsedFile, props: &Props<'_>) -> Option<Finding> {
    let query_fn = props
        .get("queryFn")
        .copied()
        .filter(|node| FN_VALUE_KINDS.contains(&node.kind()))?;
    let body = query_fn
        .child_by_field_name("body")
        .filter(|body| body.kind() == "statement_block")?;
    let has_return = owned(body).into_iter().any(|node| {
        node.kind() == "return_statement" && named_children(node).into_iter().any(|child| child.kind() != "comment")
    });
    (!has_return).then(|| query_finding(parsed, query_fn, Severity::Error, VOID_QUERY_FN_MSG))
}

pub(super) fn query_option_findings(parsed: &ParsedFile, props: &Props<'_>, check_fetch: bool) -> Vec<Finding> {
    let mut findings = deprecated_callback_findings(parsed, props);
    if let Some(found) = void_query_fn_finding(parsed, props) {
        findings.push(found);
    }
    if check_fetch && let Some(query_fn) = props.get("queryFn").copied() {
        findings.extend(query_fetch_findings(parsed, query_fn));
    }
    findings
}
