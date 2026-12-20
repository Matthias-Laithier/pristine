mod keys;
mod options;
mod promises;
mod props;
#[cfg(test)]
mod tests;
use crate::checks::boundaries::frontend_b::common::{
    FETCH_CALLEES, LazySet, Names, NodeMap, ScriptContext, arguments, callee_text, check_finding, compact_text,
    eligible, enclosing_body_function, enclosing_function, lazy_set, non_comment_children, outer_nodes, owned,
    parent_member_call, scope_role, subtree, tail, text, trim_quotes,
};
use crate::checks::definitions::{CheckLanguages, FileCheck, FindingScope};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::calls::has_unknown_argument;
use crate::syntax::{FUNCTION_KINDS, ParsedFile, named_children};
use keys::fn_findings;
use options::{invalidate_finding, query_option_findings};
use promises::unhandled_mutate_async_finding;
use props::first_object_props;
use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;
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

static DOM_EVENT_PROPS: LazySet = lazy_set!(concat!(
    "onClick onDoubleClick onSubmit onChange onInput onFocus onBlur onKeyDown onKeyUp onKeyPress onMouseDown onMouseUp onMouseEnter onMouseLeave onPointerDown onPointerUp onTouchStart onTouchEnd onScroll onReset onContextMenu onDrag onDragStart onDragEnd ",
    "onDrop onPaste onCopy onCut onLoad onError onAnimationEnd onTransitionEnd onToggle onClose onCancel onSelect onInvalid onWheel",
));
pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    anchor: FindingScope::Line,
    title: "TanStack Query Keys, Cancellation, and Waterfalls",
    summary: concat!(
        "TanStack Query checks in JS/TS/JSX/TSX: local values referenced in queryFn but missing from queryKey, independent serial useSuspenseQuery waterfalls, broad invalidateQueries() calls lacking queryKey or predicate, fetch() calls inside queryFn ",
        "omitting AbortSignal, removed v4 onSuccess/onError/onSettled query callbacks, void queryFn blocks, and unhandled mutateAsync() calls. Tests and .d.ts are exempt.",
    ),
    languages: CheckLanguages::ScriptOnly,
    run: check_query_safety,
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = None;
fn query_finding(parsed: &ParsedFile, node: Node<'_>, severity: Severity, message: impl Into<String>) -> Finding {
    check_finding!(parsed, node, severity, message)
}
fn special_call_findings(
    parsed: &ParsedFile,
    call: Node<'_>,
    callee: &str,
    has_invalidate: bool,
    has_mutate: bool,
) -> Vec<Finding> {
    let mut findings = Vec::new();
    if has_invalidate && callee.ends_with(".invalidateQueries") {
        findings.extend(invalidate_finding(parsed, call));
    }
    if has_mutate && callee.ends_with(".mutateAsync") {
        findings.extend(unhandled_mutate_async_finding(parsed, call));
    }
    findings
}

fn query_call_findings<'a>(
    parsed: &'a ParsedFile,
    call: Node<'a>,
    callee: &str,
    has_fetch: bool,
    functions: &mut NodeMap<'a>,
) -> Vec<Finding> {
    let call_tail = tail(callee);
    if !QUERY_CALLS.contains(&call_tail) {
        return Vec::new();
    }
    let mut findings = Vec::new();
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
    findings
}

fn function_findings<'a>(cx: &ScriptContext<'a>, functions: &NodeMap<'a>, has_suspense: bool) -> Vec<Finding> {
    let mut ordered: Vec<Node<'_>> = functions.values().copied().collect();
    ordered.sort_by_key(|node| (node.start_byte(), std::cmp::Reverse(node.end_byte())));
    let mut findings = Vec::new();
    for function in ordered {
        if let Some(body) = function.child_by_field_name("body") {
            findings.extend(fn_findings(cx, function, body, has_suspense));
        }
    }
    findings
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
    let mut functions = FxHashMap::default();
    let mut findings = Vec::new();
    for call in parsed.nodes_of(&["call_expression"]) {
        let callee = callee_text(parsed, call);
        findings.extend(special_call_findings(parsed, call, &callee, has_invalidate, has_mutate));
        if has_query {
            findings.extend(query_call_findings(parsed, call, &callee, has_fetch, &mut functions));
        }
    }
    findings.extend(function_findings(&cx, &functions, has_suspense));
    findings
}
