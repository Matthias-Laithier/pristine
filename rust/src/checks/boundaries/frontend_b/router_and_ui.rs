use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{ParsedFile, named_children};

use super::common::{
    FETCH_CALLEES, JSX_OPENING_KINDS, SCRIPT_FN_KINDS, ScriptContext, assigned_call_names, callee_text, compact_text,
    eligible, finding, is_in_service_dir, is_static_template, jsx_attributes, parent_has, subtree, tag_name, text,
    trim_quotes,
};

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

fn router_finding(parsed: &ParsedFile, node: Node<'_>, severity: Severity, message: impl Into<String>) -> Finding {
    finding(parsed, node, CHECK_ID, severity, message)
}

fn is_ui_fn<'a>(cx: &ScriptContext<'a>, node: Node<'a>, cache: &mut FxHashMap<usize, bool>) -> bool {
    if let Some(found) = cache.get(&node.id()) {
        return *found;
    }
    let found = cx.scope_role(node, true).identified;
    cache.insert(node.id(), found);
    found
}

fn in_ui_fn<'a>(cx: &ScriptContext<'a>, node: Node<'a>, cache: &mut FxHashMap<usize, bool>) -> bool {
    let mut holder = node.parent();
    while let Some(current) = holder {
        if SCRIPT_FN_KINDS.contains(&current.kind()) && is_ui_fn(cx, current, cache) {
            return true;
        }
        holder = current.parent();
    }
    false
}

fn is_network_ctor(ctor: &str) -> bool {
    matches!(
        ctor,
        "WebSocket"
            | "EventSource"
            | "XMLHttpRequest"
            | "window.WebSocket"
            | "window.EventSource"
            | "window.XMLHttpRequest"
            | "globalThis.WebSocket"
            | "globalThis.EventSource"
            | "globalThis.XMLHttpRequest"
    )
}

fn network_findings<'a>(cx: &ScriptContext<'a>) -> Vec<Finding> {
    let parsed = cx.parsed;
    let mut cache = FxHashMap::default();
    let mut findings = Vec::new();
    if parsed.text.contains("fetch") {
        for call in parsed.nodes_of(&["call_expression"]) {
            let callee = callee_text(parsed, call);
            if FETCH_CALLEES.contains(&callee.as_ref()) && in_ui_fn(cx, call, &mut cache) {
                findings.push(router_finding(
                    parsed,
                    call,
                    Severity::Error,
                    format!("direct '{callee}()' in UI component; {NETWORK_FIX}"),
                ));
            }
        }
    }
    if NET_CTOR_NAMES.iter().any(|name| parsed.text.contains(name)) {
        for expression in parsed.nodes_of(&["new_expression"]) {
            let ctor = compact_text(parsed, expression.child_by_field_name("constructor"));
            if is_network_ctor(&ctor) && in_ui_fn(cx, expression, &mut cache) {
                findings.push(router_finding(
                    parsed,
                    expression,
                    Severity::Error,
                    format!("direct 'new {ctor}()' in UI component; {NETWORK_FIX}"),
                ));
            }
        }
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
    if inner.kind() == "string" {
        return Some(trim_quotes(text(parsed, Some(inner))));
    }
    if value.kind() == "jsx_expression" && inner.kind() == "template_string" && is_static_template(inner) {
        return Some(text(parsed, Some(inner)).trim_matches('`'));
    }
    None
}

fn flagged_href<'a>(parsed: &'a ParsedFile, attrs: &FxHashMap<&'a str, Option<Node<'a>>>) -> Option<&'a str> {
    let href = static_string_attr(parsed, attrs.get("href").copied().flatten())?;
    if !href.starts_with('/') || href.starts_with("//") || href.starts_with("/api/") {
        return None;
    }
    let path = href
        .split('?')
        .next()
        .unwrap_or(href)
        .split('#')
        .next()
        .unwrap_or(href)
        .to_lowercase();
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
    let mut findings = Vec::new();
    for element in cx.jsx_openings() {
        if tag_name(parsed, *element) != "a" {
            continue;
        }
        let attrs = jsx_attributes(parsed, *element);
        if let Some(href) = flagged_href(parsed, &attrs) {
            findings.push(router_finding(
                parsed,
                *element,
                Severity::Error,
                format!("internal anchor href='{href}'; {LINK_FIX}"),
            ));
        }
    }
    findings
}

fn references_lazy(parsed: &ParsedFile, node: Node<'_>, lazy_names: &FxHashSet<&str>) -> bool {
    !lazy_names.is_empty()
        && subtree(node)
            .into_iter()
            .any(|child| child.kind() == "identifier" && lazy_names.contains(text(parsed, Some(child))))
}

fn route_object_info<'a>(
    parsed: &'a ParsedFile,
    object: Node<'a>,
    lazy_names: &FxHashSet<&'a str>,
) -> (bool, Option<Node<'a>>) {
    let mut is_lazy = references_lazy(parsed, object, lazy_names);
    let mut children_array = None;
    for child in named_children(object) {
        let key_node = child
            .child_by_field_name("key")
            .or_else(|| child.child_by_field_name("name"));
        let key = text(parsed, Some(key_node.unwrap_or(child)));
        let value = if child.kind() == "pair" {
            child.child_by_field_name("value")
        } else {
            None
        };
        if key == "lazy" {
            is_lazy = true;
        } else if key == "children" && value.is_some_and(|node| node.kind() == "array") {
            children_array = value;
        }
    }
    (is_lazy, children_array)
}

fn count_router_array<'a>(parsed: &'a ParsedFile, array: Node<'a>, lazy_names: &FxHashSet<&'a str>) -> (usize, bool) {
    let mut total = 0usize;
    let mut has_lazy = false;
    let mut pending = vec![array];
    while let Some(current) = pending.pop() {
        for object in named_children(current)
            .into_iter()
            .filter(|node| node.kind() == "object")
        {
            let (lazy, children) = route_object_info(parsed, object, lazy_names);
            total += 1;
            has_lazy |= lazy;
            if let Some(children) = children {
                pending.push(children);
            }
        }
    }
    (total, has_lazy)
}

fn router_call_findings<'a>(parsed: &'a ParsedFile, lazy_names: &FxHashSet<&'a str>) -> Vec<Finding> {
    let mut findings = Vec::new();
    for call in parsed.nodes_of(&["call_expression"]) {
        let callee = callee_text(parsed, call);
        let call_tail = super::common::tail(&callee);
        if !ROUTER_FACTORIES.contains(&call_tail) {
            continue;
        }
        let Some(args) = call.child_by_field_name("arguments") else {
            continue;
        };
        let Some(first) = args.named_child(0) else {
            continue;
        };
        if first.kind() != "array" {
            continue;
        }
        let (count, has_lazy) = count_router_array(parsed, first, lazy_names);
        if count >= MIN_MEGA_ROUTER_ROUTES && !has_lazy {
            findings.push(router_finding(
                parsed,
                call,
                Severity::Warning,
                format!("{call_tail} defines {count} routes with no lazy loading; {SPLIT_FIX}"),
            ));
        }
    }
    findings
}

fn routes_jsx_findings<'a>(parsed: &'a ParsedFile, lazy_names: &FxHashSet<&'a str>) -> Vec<Finding> {
    let mut findings = Vec::new();
    for element in parsed.nodes_of(&["jsx_element"]) {
        let Some(open_tag) = element.child_by_field_name("open_tag") else {
            continue;
        };
        if tag_name(parsed, open_tag) != "Routes" {
            continue;
        }
        let routes: Vec<Node<'a>> = subtree(element)
            .into_iter()
            .filter(|node| JSX_OPENING_KINDS.contains(&node.kind()) && tag_name(parsed, *node) == "Route")
            .collect();
        let has_lazy = routes.iter().any(|route| {
            jsx_attributes(parsed, *route).contains_key("lazy") || references_lazy(parsed, *route, lazy_names)
        });
        if routes.len() >= MIN_MEGA_ROUTER_ROUTES && !has_lazy {
            findings.push(router_finding(
                parsed,
                element,
                Severity::Warning,
                format!(
                    "<Routes> defines {} routes with no lazy loading; {SPLIT_FIX}",
                    routes.len()
                ),
            ));
        }
    }
    findings
}

fn imports_router(parsed: &ParsedFile) -> bool {
    parsed.nodes_of(&["import_statement"]).into_iter().any(|statement| {
        matches!(
            trim_quotes(text(parsed, statement.child_by_field_name("source"))),
            "react-router" | "react-router-dom"
        )
    })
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
    let scan_network = has_network && cx.has_jsx() && !parent_has(parsed.pure_path(), "api");
    let mut findings = if scan_network {
        network_findings(&cx)
    } else {
        Vec::new()
    };
    if !findings.is_empty() && is_in_service_dir(&parsed.path) {
        findings.clear();
    }
    if !has_router || !imports_router(parsed) {
        return findings;
    }
    let has_jsx = text_value.contains('<') && cx.has_jsx();
    if has_jsx && text_value.contains("href") {
        findings.extend(anchor_findings(&cx));
    }
    let check_calls = text_value.contains("createBrowserRouter") || text_value.contains("createHashRouter");
    let check_routes = has_jsx && text_value.contains("Routes") && text_value.contains("Route");
    if check_calls || check_routes {
        let lazy_names = if text_value.contains("lazy") {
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
    }
    findings
}

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "UI Network Isolation and React Router Hygiene",
    summary: concat!(
        "Direct browser network calls (fetch, WebSocket, EventSource, XMLHttpRequest) in JSX/TSX UI components ",
        "outside services/, api/, or contract.service_dirs; internal <a href='/...'> tags in React Router files; ",
        "and createBrowserRouter/createHashRouter/<Routes> definitions with 6+ routes and zero lazy routes. ",
        "Tests and .d.ts are exempt."
    ),
    languages: CheckLanguages::ScriptOnly,
    run: check_router_and_ui,
};
