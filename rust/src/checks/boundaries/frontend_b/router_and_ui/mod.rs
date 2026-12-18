mod routes;
use super::common::{
    FETCH_CALLEES, JSX_OPENING_KINDS, JsxAttrs, LazySet, Names, ScriptContext, arguments, assigned_call_names,
    callee_text, check_finding, compact_text, eligible, is_in_service_dir, is_static_template, jsx_attributes,
    lazy_set, parent_has, subtree, tag_name, tail, text, trim_quotes,
};
use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{ParsedFile, named_children};
use routes::{imports_router, router_call_findings, routes_jsx_findings};
use rustc_hash::FxHashSet;
use tree_sitter::Node;
const CHECK_ID: &str = "SAFE-36";
const MIN_MEGA_ROUTER_ROUTES: usize = 6;
const NET_CTOR_NAMES: &[&str] = &["WebSocket", "EventSource", "XMLHttpRequest"];
const ROUTER_FACTORIES: &[&str] = &["createBrowserRouter", "createHashRouter"];
const LAZY_CALLEES: &[&str] = &["lazy", "React.lazy"];
const STATIC_FILE_SUFFIXES: &[&str] = &[".pdf", ".csv", ".zip", ".png", ".svg", ".json"];
const NETWORK_FIX: &str = "move network calls to services/ or api/";
const LINK_FIX: &str =
    "use React Router <Link to=\"...\"> instead of an internal <a href=\"...\"> to avoid full page reloads";

const SPLIT_FIX: &str = "code-split large route tables with lazy route modules or React.lazy";
static NETWORK_CTORS: LazySet = lazy_set!(
    "WebSocket EventSource XMLHttpRequest window.WebSocket window.EventSource window.XMLHttpRequest globalThis.WebSocket globalThis.EventSource globalThis.XMLHttpRequest",
);
pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "UI Network Isolation and React Router Hygiene",
    summary: concat!(
        "Direct browser network calls (fetch, WebSocket, EventSource, XMLHttpRequest) in JSX/TSX UI components outside services/, api/, or contract.service_dirs; internal <a href='/...'> tags in React Router files; and createBrowserRouter/createHashRouter/<Routes> ",
        "definitions with 6+ routes and zero lazy routes. Tests and .d.ts are exempt.",
    ),
    languages: CheckLanguages::ScriptOnly,
    run: check_router_and_ui,
};
fn scan_network_findings<'a>(cx: &ScriptContext<'a>, has_network: bool) -> Vec<Finding> {
    let parsed = cx.parsed;
    let scan = has_network && cx.has_jsx() && !parent_has(parsed.pure_path(), "api");
    let mut findings = if scan { network_findings(cx) } else { Vec::new() };
    if !findings.is_empty() && is_in_service_dir(&parsed.path) {
        findings.clear();
    }
    findings
}

fn router_findings<'a>(parsed: &'a ParsedFile, cx: &ScriptContext<'a>, has_jsx: bool) -> Vec<Finding> {
    let text = &parsed.text;
    let mut findings = Vec::new();
    if has_jsx && text.contains("href") {
        findings.extend(anchor_findings(cx));
    }
    let check_calls = text.contains("createBrowserRouter") || text.contains("createHashRouter");
    let check_routes = has_jsx && text.contains("Routes") && text.contains("Route");
    if !check_calls && !check_routes {
        return findings;
    }
    let lazy_names = if text.contains("lazy") {
        assigned_call_names(parsed, LAZY_CALLEES, false)
    } else {
        FxHashSet::default()
    };
    if check_calls {
        findings.extend(router_call_findings(parsed, &lazy_names));
    }
    if check_routes {
        findings.extend(routes_jsx_findings(parsed, &lazy_names));
    }
    findings
}

pub fn check_router_and_ui(parsed: &ParsedFile) -> Vec<Finding> {
    if !eligible(parsed) {
        return Vec::new();
    }
    let text_value = &parsed.text;
    let has_network = text_value.contains('<')
        && (text_value.contains("fetch") || NET_CTOR_NAMES.iter().any(|name| text_value.contains(name)));
    let has_router = text_value.contains("react-router");
    if !has_network && !has_router {
        return Vec::new();
    }
    let cx = ScriptContext::new(parsed);
    let mut findings = scan_network_findings(&cx, has_network);
    if !has_router || !imports_router(parsed) {
        return findings;
    }
    let has_jsx = text_value.contains('<') && cx.has_jsx();
    findings.extend(router_findings(parsed, &cx, has_jsx));
    findings
}

fn in_ui_fn<'a>(cx: &ScriptContext<'a>, node: Node<'a>) -> bool {
    cx.enclosing_role(node, true, |role| role.identified()).is_some()
}

fn fetch_finding<'a>(cx: &ScriptContext<'a>, call: Node<'a>) -> Option<Finding> {
    let callee = callee_text(cx.parsed, call);
    if !FETCH_CALLEES.contains(&callee.as_ref()) || !in_ui_fn(cx, call) {
        return None;
    }
    Some(check_finding!(
        cx.parsed,
        call,
        Severity::Error,
        format!("direct '{callee}()' in UI component; {NETWORK_FIX}"),
    ))
}

fn constructor_finding<'a>(cx: &ScriptContext<'a>, expression: Node<'a>) -> Option<Finding> {
    let ctor = compact_text(cx.parsed, expression.child_by_field_name("constructor"));
    if !NETWORK_CTORS.contains(ctor.as_ref()) || !in_ui_fn(cx, expression) {
        return None;
    }
    Some(check_finding!(
        cx.parsed,
        expression,
        Severity::Error,
        format!("direct 'new {ctor}()' in UI component; {NETWORK_FIX}"),
    ))
}

fn network_findings<'a>(cx: &ScriptContext<'a>) -> Vec<Finding> {
    let parsed = cx.parsed;
    let mut findings = Vec::new();
    if parsed.text.contains("fetch") {
        findings.extend(
            parsed
                .nodes_of(&["call_expression"])
                .into_iter()
                .filter_map(|call| fetch_finding(cx, call)),
        );
    }
    if NET_CTOR_NAMES.iter().any(|name| parsed.text.contains(name)) {
        findings.extend(
            parsed
                .nodes_of(&["new_expression"])
                .into_iter()
                .filter_map(|expression| constructor_finding(cx, expression)),
        );
    }
    findings
}
fn static_string_attr<'a>(parsed: &'a ParsedFile, value: Option<Node<'a>>) -> Option<&'a str> {
    let value = value?;
    let inner = if value.kind() == "jsx_expression" && value.named_child_count() == 1 {
        value.named_child(0).unwrap_or(value)
    } else {
        value
    };
    match inner.kind() {
        "string" => Some(trim_quotes(text(parsed, Some(inner)))),
        "template_string" if value.kind() == "jsx_expression" && is_static_template(inner) => {
            Some(text(parsed, Some(inner)).trim_matches('`'))
        }
        _ => None,
    }
}

fn flagged_href<'a>(parsed: &'a ParsedFile, attrs: &JsxAttrs<'a, 'a>) -> Option<&'a str> {
    let href = static_string_attr(parsed, attrs.get("href").copied().flatten())?;
    if !href.starts_with('/') || href.starts_with("//") || href.starts_with("/api/") {
        return None;
    }
    let path = href.split(['?', '#']).next().unwrap_or(href).to_lowercase();
    if STATIC_FILE_SUFFIXES.iter().any(|suffix| path.ends_with(suffix)) || attrs.contains_key("download") {
        return None;
    }
    let target = static_string_attr(parsed, attrs.get("target").copied().flatten())
        .unwrap_or("")
        .trim()
        .to_lowercase();
    let external = static_string_attr(parsed, attrs.get("rel").copied().flatten())
        .unwrap_or("")
        .to_lowercase();
    if target == "_blank" || external.split_whitespace().any(|token| token == "external") {
        return None;
    }
    Some(href)
}

fn anchor_findings<'a>(cx: &ScriptContext<'a>) -> Vec<Finding> {
    let parsed = cx.parsed;
    cx.jsx_openings()
        .iter()
        .filter(|element| tag_name(parsed, **element) == "a")
        .filter_map(|element| {
            let attrs = jsx_attributes(parsed, *element);
            flagged_href(parsed, &attrs).map(|href| {
                check_finding!(
                    parsed,
                    *element,
                    Severity::Error,
                    format!("internal anchor href='{href}'; {LINK_FIX}")
                )
            })
        })
        .collect()
}
