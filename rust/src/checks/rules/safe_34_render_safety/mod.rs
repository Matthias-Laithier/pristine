mod body;
mod hints;
mod lazy_init;
mod providers;
mod refs;
mod setters;
#[cfg(test)]
mod tests;

use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use crate::checks::boundaries::frontend_b::common::{
    FETCH_CALLEES, LazySet, Names, SCRIPT_FN_KINDS, ScopeRole, ScriptContext, assigned_call_names, callee_text,
    check_finding, compact_text, eligible, enclosing_body_function, finding, has_hook_token, jsx_attr, lazy_set,
    non_comment_children, scope_role, tag_name, text, unwrap_parens,
};
use crate::checks::definitions::{CheckLanguages, FileCheck, FindingScope};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::is_async;
use crate::syntax::{FUNCTION_KINDS, ParsedFile, line_of, named_children};
use body::collect_body_findings;
use hints::{CALL_ALLOC_AC, RenderHints, SIDE_EFFECT_AC, may_have_render_safety_issue};
use providers::{length_leak_findings, provider_findings};
use refs::collect_ref_accesses;
use setters::collect_setters;

const CHECK_ID: &str = "SAFE-34";
const CREATE_CONTEXT_CALLEES: &[&str] = &["createContext", "React.createContext"];
const INSERTION_CALLEES: &[&str] = &["useInsertionEffect", "React.useInsertionEffect"];
const PROVIDER_FIX: &str =
    "memoize the Context Provider value with useMemo/useCallback or lift static values to module scope";
const ALLOC_FIX: &str = "move this allocation to module scope, a lazy useState initializer, or useMemo";
const EFFECT_FIX: &str = "move render-body side effects into event handlers or a dedicated data/store primitive";
const INSERTION_FIX: &str = "avoid useInsertionEffect in application code; reserve it for CSS-in-JS libraries";
const REF_FIX: &str = "do not read or write ref.current during render; move ref access into an event handler, ref callback, or external-store subscriber (never useEffect)";
const SETTER_FIX: &str =
    "do not call a useState setter unconditionally during render; derive state or guard the update";

type FnMap<'a> = FxHashMap<usize, Node<'a>>;
type BodyFindings = FxHashMap<usize, Vec<(usize, Finding)>>;

static UNSTABLE_KINDS: LazySet = lazy_set!("object array arrow_function function_expression new_expression");
static NEW_TOKENS: LazySet = lazy_set!("QueryClient WebSocket EventSource Worker BroadcastChannel Intl");
static CALL_ALLOC_TOKENS: LazySet =
    lazy_set!("Router createContext axios object union discriminatedUnion useInsertionEffect");
static SIDE_EFFECT_TOKENS: LazySet = lazy_set!("fetch mutate Storage setTimeout queueMicrotask scrollTo");
static NEW_ALLOCATION_CTORS: LazySet = lazy_set!(
    "QueryClient WebSocket EventSource Worker BroadcastChannel Intl.NumberFormat Intl.DateTimeFormat Intl.Collator Intl.RelativeTimeFormat"
);
static CALL_ALLOCATION_CALLEES: LazySet = lazy_set!(
    "createContext React.createContext createBrowserRouter createHashRouter axios.create z.object z.union z.discriminatedUnion"
);
static SIDE_EFFECT_CALLEES: LazySet = lazy_set!(
    "setTimeout window.setTimeout queueMicrotask window.scrollTo localStorage.setItem localStorage.removeItem localStorage.clear sessionStorage.setItem sessionStorage.removeItem sessionStorage.clear"
);

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    anchor: FindingScope::Line,
    title: "React Render Purity, Context Stability, and Allocations",
    summary: concat!(
        "Unstable Context Provider values (inline or unmemoized local objects/arrays/functions/new expressions), stateful or expensive allocations in component/hook render bodies (QueryClient, routers, createContext, Zod schemas, Intl formatters, axios.create, ",
        "WebSocket/EventSource/Worker/BroadcastChannel), direct render-body side effects (fetch, mutate, web storage writes, timers, scrollTo, document.title), reading or writing useRef().current during render, unconditional render useState setters, ",
        "and useInsertionEffect in JS/TS/JSX/TSX. Tests and .d.ts are exempt.",
    ),
    languages: CheckLanguages::ScriptOnly,
    run: check_render_safety,
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = None;

fn err(parsed: &ParsedFile, node: Node<'_>, message: String) -> Finding {
    check_finding!(parsed, node, Severity::Error, message)
}

fn fn_role<'a>(cx: &ScriptContext<'a>, function: Node<'a>) -> ScopeRole<'a> {
    let script_body = SCRIPT_FN_KINDS.contains(&function.kind())
        && function
            .child_by_field_name("body")
            .is_some_and(|body| !FUNCTION_KINDS.contains(&body.kind()));
    if script_body {
        scope_role(cx, function, true)
    } else {
        ScopeRole::default()
    }
}

fn ordered_render_findings<'a>(
    functions: &FnMap<'a>,
    body_by_function: &mut BodyFindings,
    refs_by_function: &mut BodyFindings,
    setters_by_function: &mut FxHashMap<usize, Vec<Finding>>,
) -> Vec<Finding> {
    let mut ordered: Vec<Node<'_>> = functions.values().copied().collect();
    ordered.sort_by_key(|node| (node.start_byte(), std::cmp::Reverse(node.end_byte())));
    let mut findings = Vec::new();
    for function in ordered {
        let id = function.id();
        let mut items = body_by_function.remove(&id).unwrap_or_default();
        items.extend(refs_by_function.remove(&id).unwrap_or_default());
        items.sort_by_key(|(start, _)| *start);
        findings.extend(items.into_iter().map(|(_, finding)| finding));
        findings.extend(setters_by_function.remove(&id).unwrap_or_default());
    }
    findings
}

fn supplemental_render_findings<'a>(parsed: &'a ParsedFile, cx: &ScriptContext<'a>, has_jsx: bool) -> Vec<Finding> {
    let mut findings = Vec::new();
    if has_jsx && (parsed.text.contains("Provider") || parsed.text.contains("createContext")) {
        findings.extend(provider_findings(cx));
    }
    if has_jsx {
        findings.extend(length_leak_findings(parsed));
    }
    findings
}

fn maybe_collect<T: Default>(enabled: bool, collect: impl FnOnce() -> T) -> T {
    if enabled { collect() } else { T::default() }
}

fn collect_context_findings<'a>(
    parsed: &'a ParsedFile,
    cx: &ScriptContext<'a>,
    hints: RenderHints,
    has_jsx: bool,
) -> Vec<Finding> {
    let (mut functions, mut body_by_function) =
        maybe_collect(hints.needs_body(), || collect_body_findings(cx, has_jsx));
    let (setter_functions, mut setters_by_function) =
        maybe_collect(has_jsx && hints.may_setter, || collect_setters(cx));
    let (ref_functions, mut refs_by_function) = maybe_collect(hints.may_ref, || collect_ref_accesses(cx));
    functions.extend(setter_functions);
    functions.extend(ref_functions);
    let mut findings = ordered_render_findings(
        &functions,
        &mut body_by_function,
        &mut refs_by_function,
        &mut setters_by_function,
    );
    findings.extend(supplemental_render_findings(parsed, cx, has_jsx));
    findings
}

pub fn check_render_safety(parsed: &ParsedFile) -> Vec<Finding> {
    if !eligible(parsed) || !may_have_render_safety_issue(&parsed.text) {
        return Vec::new();
    }
    let hints = RenderHints::detect(parsed.bytes());
    if !hints.any() {
        return Vec::new();
    }
    if !hints.needs_context() {
        return length_leak_findings(parsed);
    }
    let cx = ScriptContext::new(parsed);
    let has_jsx = parsed.text.contains('<') && cx.has_jsx();
    if !has_jsx && !has_hook_token(parsed) {
        return Vec::new();
    }
    collect_context_findings(parsed, &cx, hints, has_jsx)
}
