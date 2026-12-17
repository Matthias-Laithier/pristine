use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::calls::has_unknown_argument;
use crate::syntax::{FUNCTION_KINDS, ParsedFile, named_children};

use super::common::{
    FETCH_CALLEES, ScriptContext, arguments, callee_text, eligible, enclosing_body_function, enclosing_function,
    finding, non_comment_children, owned, subtree, tail, text, trim_quotes,
};

const CHECK_ID: &str = "SAFE-35";
const QUERY_CALLS: &[&str] = &["useQuery", "useSuspenseQuery", "useInfiniteQuery", "queryOptions"];
const QUERY_FN_KINDS: &[&str] = &[
    "function_declaration",
    "arrow_function",
    "function_expression",
    "method_definition",
];
const FN_VALUE_KINDS: &[&str] = &["arrow_function", "function_expression", "method_definition"];
const IDENT_KINDS: &[&str] = &["identifier", "shorthand_property_identifier"];
const KEY_FIX: &str = "include every local variable used in queryFn inside queryKey so the cache invalidates on change";
const WATERFALL_FIX: &str =
    "combine independent useSuspenseQuery calls into useSuspenseQueries to avoid serial waterfalls";
const INVALIDATE_FIX: &str =
    "pass a specific queryKey or predicate to invalidateQueries instead of clearing the entire cache";
const CALLBACK_FIX: &str = "onSuccess/onError/onSettled were removed from useQuery in TanStack Query v5; derive with select or handle in event/mutation callbacks";
const VOID_QUERY_FN_MSG: &str = "queryFn must return data (returning undefined throws in TanStack Query v5)";
const MUTATE_ASYNC_MSG: &str = "unhandled mutateAsync() rejects uncaught; wrap in try/catch or use mutate()";
const SIGNAL_FIX: &str = "pass the queryFn AbortSignal to fetch(..., { signal }) so cancelled queries abort in flight";

type Props<'a> = FxHashMap<&'a str, Node<'a>>;
type Names<'a> = FxHashSet<&'a str>;

fn query_finding(parsed: &ParsedFile, node: Node<'_>, severity: Severity, message: impl Into<String>) -> Finding {
    finding(parsed, node, CHECK_ID, severity, message)
}

fn object_props<'a>(parsed: &'a ParsedFile, object: Node<'a>) -> (Props<'a>, bool) {
    let mut props = FxHashMap::default();
    let mut spread = false;
    for child in named_children(object) {
        if child.kind() == "spread_element" {
            spread = true;
            continue;
        }
        if !matches!(
            child.kind(),
            "pair" | "shorthand_property_identifier" | "method_definition"
        ) {
            continue;
        }
        let key_node = child
            .child_by_field_name("key")
            .or_else(|| child.child_by_field_name("name"))
            .unwrap_or(child);
        let value = if child.kind() == "pair" {
            child.child_by_field_name("value")
        } else {
            Some(child)
        };
        let raw_key = text(parsed, Some(key_node));
        let key = if key_node.kind() == "string" {
            trim_quotes(raw_key)
        } else {
            raw_key
        };
        if let Some(value) = value {
            props.insert(key, value);
        }
    }
    (props, spread)
}

fn pattern_names<'a>(parsed: &'a ParsedFile, roots: &[Option<Node<'a>>]) -> Names<'a> {
    let mut names = FxHashSet::default();
    let mut pending: Vec<Node<'a>> = roots.iter().filter_map(|node| *node).collect();
    while let Some(current) = pending.pop() {
        if matches!(current.kind(), "identifier" | "shorthand_property_identifier_pattern") {
            names.insert(text(parsed, Some(current)));
            continue;
        }
        let field = match current.kind() {
            "required_parameter" | "optional_parameter" => Some("pattern"),
            "pair_pattern" => Some("value"),
            "assignment_pattern" | "object_assignment_pattern" => Some("left"),
            _ => None,
        };
        if let Some(child) = field.and_then(|field| current.child_by_field_name(field)) {
            pending.push(child);
        } else if matches!(
            current.kind(),
            "rest_pattern" | "rest_parameter" | "object_pattern" | "array_pattern" | "formal_parameters"
        ) {
            pending.extend(named_children(current));
        }
    }
    names.retain(|name| !name.is_empty());
    names
}

fn is_callee_root(node: Node<'_>) -> bool {
    let mut current = node;
    while let Some(parent) = current.parent() {
        if parent.kind() != "member_expression" {
            break;
        }
        if parent.child_by_field_name("object") != Some(current) {
            break;
        }
        current = parent;
    }
    current.parent().is_some_and(|parent| {
        parent.kind() == "call_expression" && parent.child_by_field_name("function") == Some(current)
    })
}

fn refs<'a>(parsed: &'a ParsedFile, node: Node<'a>, skip_callees: bool) -> Names<'a> {
    let mut names = FxHashSet::default();
    for current in subtree(node) {
        if IDENT_KINDS.contains(&current.kind()) && (!skip_callees || !is_callee_root(current)) {
            names.insert(text(parsed, Some(current)));
        }
    }
    names
}

fn bound_names<'a>(parsed: &'a ParsedFile, call: Node<'a>) -> Names<'a> {
    let mut holder = call.parent();
    while let Some(current) = holder {
        if !matches!(
            current.kind(),
            "parenthesized_expression" | "member_expression" | "non_null_expression" | "as_expression"
        ) {
            break;
        }
        holder = current.parent();
    }
    holder
        .filter(|node| node.kind() == "variable_declarator")
        .map(|node| pattern_names(parsed, &[node.child_by_field_name("name")]))
        .unwrap_or_default()
}

fn first_object_props<'a>(parsed: &'a ParsedFile, call: Node<'a>) -> Option<Props<'a>> {
    let args = call.child_by_field_name("arguments")?;
    let first = args.named_child(0)?;
    (first.kind() == "object").then(|| object_props(parsed, first).0)
}

fn fn_local_patterns<'a>(function: Node<'a>) -> Vec<Option<Node<'a>>> {
    let mut patterns = Vec::new();
    for current in subtree(function) {
        if matches!(current.kind(), "variable_declarator" | "function_declaration") {
            patterns.push(current.child_by_field_name("name"));
        } else if FUNCTION_KINDS.contains(&current.kind()) {
            patterns.push(current.child_by_field_name("parameter"));
            patterns.push(current.child_by_field_name("parameters"));
        } else if current.kind() == "catch_clause" {
            patterns.push(current.child_by_field_name("parameter"));
        }
    }
    patterns
}

fn missing_key<'a>(parsed: &'a ParsedFile, call: Node<'a>, props: &Props<'a>, scoped: &Names<'a>) -> Option<Finding> {
    let key_node = props.get("queryKey").copied()?;
    let fn_node = props.get("queryFn").copied()?;
    if !FN_VALUE_KINDS.contains(&fn_node.kind()) || IDENT_KINDS.contains(&key_node.kind()) {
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
    if missing.is_empty() {
        return None;
    }
    missing.sort_unstable();
    Some(query_finding(
        parsed,
        call,
        Severity::Error,
        format!("queryFn uses {} missing from queryKey; {KEY_FIX}", missing.join(", ")),
    ))
}

fn record_decl<'a>(
    parsed: &'a ParsedFile,
    node: Node<'a>,
    declarations: &mut Vec<(usize, Names<'a>)>,
    prior: &mut Names<'a>,
    track_prior: bool,
) {
    let value = node.child_by_field_name("value");
    let names = pattern_names(parsed, &[node.child_by_field_name("name")]);
    if value.is_none_or(|node| !FN_VALUE_KINDS.contains(&node.kind())) {
        declarations.push((node.end_byte(), names.clone()));
    }
    if track_prior
        && let Some(value) = value
        && !prior.is_disjoint(&refs(parsed, value, false))
    {
        prior.extend(names);
    }
}

fn fn_findings<'a>(cx: &ScriptContext<'a>, function: Node<'a>, body: Node<'a>, has_suspense: bool) -> Vec<Finding> {
    let parsed = cx.parsed;
    let mut findings = Vec::new();
    if FUNCTION_KINDS.contains(&body.kind()) {
        return findings;
    }
    let check_waterfall = has_suspense && cx.scope_role(function, false).identified;
    let params = pattern_names(
        parsed,
        &[
            function.child_by_field_name("parameter"),
            function.child_by_field_name("parameters"),
        ],
    );
    let mut declarations = Vec::new();
    let mut prior = Names::default();
    let mut seen = 0usize;
    for node in std::iter::once(body).chain(owned(body)) {
        if node.kind() == "variable_declarator" {
            record_decl(parsed, node, &mut declarations, &mut prior, check_waterfall && seen > 0);
        }
        if node.kind() != "call_expression" {
            continue;
        }
        let callee = callee_text(parsed, node);
        let call_tail = tail(&callee);
        if !QUERY_CALLS.contains(&call_tail) {
            continue;
        }
        let mut scoped = params.clone();
        for (end_byte, names) in &declarations {
            if *end_byte < node.start_byte() {
                scoped.extend(names.iter().copied());
            }
        }
        if let Some(props) = first_object_props(parsed, node)
            && let Some(found) = missing_key(parsed, node, &props, &scoped)
        {
            findings.push(found);
        }
        if !check_waterfall || call_tail != "useSuspenseQuery" {
            continue;
        }
        let argument_refs = node
            .child_by_field_name("arguments")
            .map(|args| refs(parsed, args, false))
            .unwrap_or_default();
        if seen > 0 && prior.is_disjoint(&argument_refs) {
            findings.push(query_finding(
                parsed,
                node,
                Severity::Warning,
                format!("independent serial useSuspenseQuery; {WATERFALL_FIX}"),
            ));
        }
        seen += 1;
        prior.extend(bound_names(parsed, node));
    }
    findings
}

fn is_broad_query_key(parsed: &ParsedFile, props: &Props<'_>) -> bool {
    let Some(key) = props.get("queryKey").copied() else {
        return true;
    };
    if text(parsed, Some(key)) == "undefined" {
        return true;
    }
    if key.kind() == "array" && non_comment_children(key).is_empty() {
        return props.get("exact").is_none_or(|exact| exact.kind() != "true");
    }
    false
}

fn invalidate_finding<'a>(parsed: &'a ParsedFile, call: Node<'a>) -> Option<Finding> {
    let args = arguments(call);
    if args.is_empty() {
        return Some(query_finding(
            parsed,
            call,
            Severity::Error,
            format!("invalidateQueries() called without filters; {INVALIDATE_FIX}"),
        ));
    }
    let (props, spread) = if args[0].kind() == "object" {
        object_props(parsed, args[0])
    } else {
        (FxHashMap::default(), true)
    };
    let has_predicate = props
        .get("predicate")
        .is_some_and(|predicate| text(parsed, Some(*predicate)) != "undefined");
    if spread || has_predicate || !is_broad_query_key(parsed, &props) {
        return None;
    }
    Some(query_finding(
        parsed,
        call,
        Severity::Error,
        format!("invalidateQueries() lacks queryKey or predicate; {INVALIDATE_FIX}"),
    ))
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
    let ctor = if argument.kind() == "new_expression" {
        super::common::compact_text(parsed, argument.child_by_field_name("constructor"))
    } else {
        "".into()
    };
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
        let has_signal = if args.len() >= 2 {
            init_has_signal(parsed, args[1])
        } else {
            !args.is_empty() && request_has_signal(parsed, args[0])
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
    let query_fn = props.get("queryFn").copied()?;
    if !FN_VALUE_KINDS.contains(&query_fn.kind()) {
        return None;
    }
    let body = query_fn.child_by_field_name("body")?;
    if body.kind() != "statement_block" {
        return None;
    }
    let has_return = owned(body).into_iter().any(|node| {
        node.kind() == "return_statement" && named_children(node).into_iter().any(|child| child.kind() != "comment")
    });
    (!has_return).then(|| query_finding(parsed, query_fn, Severity::Error, VOID_QUERY_FN_MSG))
}

fn query_option_findings(parsed: &ParsedFile, props: &Props<'_>, check_fetch: bool) -> Vec<Finding> {
    let mut findings = deprecated_callback_findings(parsed, props);
    if let Some(found) = void_query_fn_finding(parsed, props) {
        findings.push(found);
    }
    if check_fetch && let Some(query_fn) = props.get("queryFn").copied() {
        findings.extend(query_fetch_findings(parsed, query_fn));
    }
    findings
}

fn chained_call(node: Node<'_>) -> Option<(Node<'_>, Node<'_>)> {
    let mut current = node;
    while current
        .parent()
        .is_some_and(|parent| parent.kind() == "parenthesized_expression")
    {
        current = current.parent().expect("checked above");
    }
    let member = current.parent()?;
    if member.kind() != "member_expression" || member.child_by_field_name("object") != Some(current) {
        return None;
    }
    let call = member.parent()?;
    if call.kind() != "call_expression" || call.child_by_field_name("function") != Some(member) {
        return None;
    }
    Some((member, call))
}

fn handles_rejection(parsed: &ParsedFile, member: Node<'_>, next_call: Node<'_>) -> bool {
    let property = text(parsed, member.child_by_field_name("property"));
    if property == "catch" {
        return true;
    }
    if property != "then" {
        return false;
    }
    next_call
        .child_by_field_name("arguments")
        .is_some_and(|args| non_comment_children(args).len() >= 2)
}

fn has_promise_catch<'a>(parsed: &ParsedFile, call: Node<'a>) -> (bool, Node<'a>) {
    let mut current = call;
    while let Some((member, next_call)) = chained_call(current) {
        if handles_rejection(parsed, member, next_call) {
            return (true, next_call);
        }
        current = next_call;
    }
    (false, current)
}

fn in_try_body(node: Node<'_>) -> bool {
    let mut current = node;
    let mut holder = node.parent();
    while let Some(parent) = holder {
        if FUNCTION_KINDS.contains(&parent.kind()) {
            return false;
        }
        if parent.kind() == "try_statement" && parent.child_by_field_name("body") == Some(current) {
            return true;
        }
        current = parent;
        holder = parent.parent();
    }
    false
}

fn is_dom_event_prop(name: &str) -> bool {
    matches!(
        name,
        "onClick"
            | "onDoubleClick"
            | "onSubmit"
            | "onChange"
            | "onInput"
            | "onFocus"
            | "onBlur"
            | "onKeyDown"
            | "onKeyUp"
            | "onKeyPress"
            | "onMouseDown"
            | "onMouseUp"
            | "onMouseEnter"
            | "onMouseLeave"
            | "onPointerDown"
            | "onPointerUp"
            | "onTouchStart"
            | "onTouchEnd"
            | "onScroll"
            | "onReset"
            | "onContextMenu"
            | "onDrag"
            | "onDragStart"
            | "onDragEnd"
            | "onDrop"
            | "onPaste"
            | "onCopy"
            | "onCut"
            | "onLoad"
            | "onError"
            | "onAnimationEnd"
            | "onTransitionEnd"
            | "onToggle"
            | "onClose"
            | "onCancel"
            | "onSelect"
            | "onInvalid"
            | "onWheel"
    )
}

fn is_dom_jsx_handler_fn(parsed: &ParsedFile, function: Node<'_>) -> bool {
    let mut current = function.parent();
    while current.is_some_and(|node| node.kind() == "parenthesized_expression") {
        current = current.and_then(|node| node.parent());
    }
    let Some(current) = current else {
        return false;
    };
    if current.kind() != "jsx_expression" || current.parent().is_none_or(|parent| parent.kind() != "jsx_attribute") {
        return false;
    }
    let attribute = current.parent().expect("checked above");
    let parts = non_comment_children(attribute);
    let name = parts.first().map(|node| text(parsed, Some(*node))).unwrap_or("");
    is_dom_event_prop(name.strip_suffix("Capture").unwrap_or(name))
}

fn is_async_function(function: Node<'_>) -> bool {
    super::common::children(function)
        .into_iter()
        .any(|child| child.kind() == "async")
}

fn unwrap_mutate_async<'a>(parsed: &ParsedFile, top: Node<'a>) -> (Node<'a>, bool, bool) {
    let mut top = top;
    let mut awaited = false;
    let mut voided = false;
    while let Some(parent) = top.parent() {
        match parent.kind() {
            "parenthesized_expression" => top = parent,
            "await_expression" => {
                awaited = true;
                top = parent;
            }
            "unary_expression" if text(parsed, parent.child_by_field_name("operator")) == "void" => {
                voided = true;
                top = parent;
            }
            _ => break,
        }
    }
    (top, awaited, voided)
}

fn unhandled_mutate_async_finding(parsed: &ParsedFile, call: Node<'_>) -> Option<Finding> {
    if in_try_body(call) {
        return None;
    }
    let (caught, chain_top) = has_promise_catch(parsed, call);
    if caught {
        return None;
    }
    let (top, awaited, voided) = unwrap_mutate_async(parsed, chain_top);
    let holder = top.parent()?;
    let enclosing = enclosing_function(call);
    let unhandled = if enclosing.is_some_and(|function| is_dom_jsx_handler_fn(parsed, function)) {
        matches!(holder.kind(), "expression_statement" | "return_statement")
            || (awaited && matches!(holder.kind(), "variable_declarator" | "assignment_expression"))
            || enclosing.is_some_and(|function| {
                holder == function
                    && holder.kind() == "arrow_function"
                    && holder.child_by_field_name("body") == Some(top)
            })
    } else if (awaited && !voided && enclosing.is_some_and(is_async_function)) || holder.kind() == "return_statement" {
        return None;
    } else {
        holder.kind() == "expression_statement"
            || (awaited && matches!(holder.kind(), "variable_declarator" | "assignment_expression"))
    };
    unhandled.then(|| query_finding(parsed, call, Severity::Warning, MUTATE_ASYNC_MSG))
}

pub fn check_query_safety(parsed: &ParsedFile) -> Vec<Finding> {
    if !eligible(parsed) {
        return Vec::new();
    }
    let text_value = &parsed.text;
    let has_query = QUERY_CALLS.iter().any(|token| text_value.contains(token));
    let has_invalidate = text_value.contains("invalidateQueries");
    let has_mutate = text_value.contains("mutateAsync");
    if !has_query && !has_invalidate && !has_mutate {
        return Vec::new();
    }
    let has_fetch = text_value.contains("fetch");
    let has_suspense = text_value.contains("useSuspenseQuery");
    let cx = ScriptContext::new(parsed);
    let mut findings = Vec::new();
    let mut functions: FxHashMap<usize, Node<'_>> = FxHashMap::default();
    for call in parsed.nodes_of(&["call_expression"]) {
        let callee = callee_text(parsed, call);
        if has_invalidate
            && callee.ends_with(".invalidateQueries")
            && let Some(found) = invalidate_finding(parsed, call)
        {
            findings.push(found);
        }
        if has_mutate
            && callee.ends_with(".mutateAsync")
            && let Some(found) = unhandled_mutate_async_finding(parsed, call)
        {
            findings.push(found);
        }
        if !has_query {
            continue;
        }
        let call_tail = tail(&callee);
        if !QUERY_CALLS.contains(&call_tail) {
            continue;
        }
        if let Some(function) = enclosing_body_function(call)
            && QUERY_FN_KINDS.contains(&function.kind())
        {
            functions.insert(function.id(), function);
        }
        if let Some(props) = first_object_props(parsed, call) {
            findings.extend(query_option_findings(
                parsed,
                &props,
                has_fetch && call_tail != "useSuspenseQuery",
            ));
        }
    }
    let mut ordered: Vec<Node<'_>> = functions.values().copied().collect();
    ordered.sort_by_key(|node| (node.start_byte(), std::cmp::Reverse(node.end_byte())));
    for function in ordered {
        if let Some(body) = function.child_by_field_name("body") {
            findings.extend(fn_findings(&cx, function, body, has_suspense));
        }
    }
    findings
}

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "TanStack Query Keys, Cancellation, and Waterfalls",
    summary: concat!(
        "TanStack Query checks in JS/TS/JSX/TSX: local values referenced in queryFn but missing from queryKey, ",
        "independent serial useSuspenseQuery waterfalls, broad invalidateQueries() calls lacking queryKey or ",
        "predicate, fetch() calls inside queryFn omitting AbortSignal, removed v4 onSuccess/onError/onSettled ",
        "query callbacks, void queryFn blocks, and unhandled mutateAsync() calls. Tests and .d.ts are exempt."
    ),
    languages: CheckLanguages::ScriptOnly,
    run: check_query_safety,
};
