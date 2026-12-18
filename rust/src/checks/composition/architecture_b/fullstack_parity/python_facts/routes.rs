use std::sync::LazyLock;

use regex::Regex;
use tree_sitter::Node;

use super::super::super::common::{named_children, python_string_value};
use super::super::mounts::Route;
use crate::syntax::node_text;

const HTTP_METHODS: &[&str] = &["get", "post", "put", "patch", "delete"];
const LEGACY_ROUTE_MARKERS: &[&str] = &[".get(", ".post(", ".put(", ".patch(", ".delete(", ".api_route("];
const MARKER: &str = "/routers/api/";
static ROUTE_DECORATOR_RE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(
        r"@[ \t\x0c]*(?:\(|[\w. \t\x0c]*(?:\\|\.[ \t\x0c]*(?:get|post|put|patch|delete|api_route)[ \t\x0c]*\()|[^\n(]*[^\x00-\x7f])",
    )
    .ok()
});
static PARAM_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"(?:\$\{[^}]+\}|\{[^}]+\}|\[[^\]]+\])").ok());
static REPEATED_SLASH_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"/+").ok());

pub(crate) fn norm_route(parts: &[&str]) -> String {
    let mut route = parts
        .iter()
        .filter(|part| !part.is_empty())
        .map(|part| part.split('?').next().unwrap_or("").trim_matches('/'))
        .collect::<Vec<_>>()
        .join("/");
    if let Some(pattern) = PARAM_RE.as_ref() {
        route = pattern.replace_all(&route, "{}").into_owned();
    }
    let rooted = format!("/{route}");
    let collapsed = match REPEATED_SLASH_RE.as_ref() {
        Some(pattern) => pattern.replace_all(&rooted, "/").into_owned(),
        None => rooted,
    };
    let trimmed = collapsed.trim_end_matches('/');
    if trimmed.is_empty() { "/" } else { trimmed }.to_string()
}

fn path_parts(path: &str) -> Vec<&str> {
    path.split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect()
}

fn marker_prefix(path: &str) -> Option<String> {
    let normalized = format!("/{}", path.trim_start_matches('/'));
    let (_, tail) = normalized.split_once(MARKER)?;
    let mut parts = path_parts(crate::imports::paths::splitext(tail).0);
    if parts.last().is_some_and(|part| *part == "route") {
        parts.pop();
    }
    let mut route_parts = vec!["api"];
    route_parts.extend(parts);
    Some(norm_route(&route_parts))
}

fn dynamic_prefix(path: &str) -> Option<String> {
    let parts = path_parts(path);
    let dynamic = parts.iter().any(|part| part.starts_with('[') && part.ends_with(']'));
    if parts.last().is_some_and(|part| *part == "route.py") || dynamic {
        let parts = path_parts(crate::imports::paths::splitext(path).0);
        return Some(norm_route(&parts));
    }
    None
}

pub(crate) fn file_router_prefix(path: &str) -> Option<String> {
    marker_prefix(path).or_else(|| dynamic_prefix(path))
}

pub(super) fn has_py_signal(text: &str) -> bool {
    text.contains("APIRouter")
        || text.contains("include_router")
        || text.contains("BaseSettings")
        || (text.contains('@')
            && LEGACY_ROUTE_MARKERS.iter().any(|marker| text.contains(marker))
            && ROUTE_DECORATOR_RE
                .as_ref()
                .is_some_and(|pattern| pattern.is_match(text)))
}

fn route_parts(text: &str, call: Node<'_>) -> Option<(String, String, String, usize)> {
    let function = call
        .child_by_field_name("function")
        .filter(|function| function.kind() == "attribute")?;
    let object = function.child_by_field_name("object")?;
    let receiver = dotted_name(text, object)?;
    let attribute = function.child_by_field_name("attribute")?;
    let method = node_text(text, attribute).to_string();
    let raw = positional_arguments(call)
        .first()
        .and_then(|argument| python_string_value(text, *argument))
        .filter(|raw| !raw.is_empty())
        .unwrap_or_else(|| keyword_string(text, call, "path"));
    Some((receiver, method, raw, call.start_position().row + 1))
}

fn api_methods(text: &str, call: Node<'_>) -> Option<Vec<String>> {
    let methods =
        keyword_node_text(text, call, "methods").and_then(|node| node.child_by_field_name("value").or(Some(node)))?;
    matches!(methods.kind(), "list" | "tuple" | "set").then(|| {
        named_children(methods)
            .into_iter()
            .filter_map(|node| python_string_value(text, node))
            .filter(|method| !method.is_empty())
            .collect()
    })
}

pub(super) fn decorator_routes(text: &str, decorator: Node<'_>) -> Vec<Route> {
    let Some(parent) = decorator.parent() else {
        return Vec::new();
    };
    if parent.kind() != "decorated_definition"
        || !parent
            .child_by_field_name("definition")
            .is_some_and(|definition| definition.kind() == "function_definition")
    {
        return Vec::new();
    }
    let Some(call) = decorator_call(decorator) else {
        return Vec::new();
    };
    let Some((receiver, method, raw, line)) = route_parts(text, call) else {
        return Vec::new();
    };
    match method.as_str() {
        method if HTTP_METHODS.contains(&method) => vec![(receiver, method.to_uppercase(), raw, line)],
        "api_route" => api_methods(text, call)
            .unwrap_or_default()
            .into_iter()
            .map(|method| (receiver.clone(), method.to_uppercase(), raw.clone(), line))
            .collect(),
        _ => Vec::new(),
    }
}

pub(super) fn dotted_name(text: &str, node: Node<'_>) -> Option<String> {
    let mut parts = Vec::new();
    let mut current = node;
    while current.kind() == "attribute" {
        parts.push(node_text(text, current.child_by_field_name("attribute")?).to_string());
        current = current.child_by_field_name("object")?;
    }
    if current.kind() != "identifier" {
        return None;
    }
    parts.push(node_text(text, current).to_string());
    parts.reverse();
    Some(parts.join("."))
}

pub(super) fn keyword_node_text<'a>(text: &str, call: Node<'a>, name: &str) -> Option<Node<'a>> {
    let arguments = call.child_by_field_name("arguments")?;
    named_children(arguments).into_iter().find(|argument| {
        argument.kind() == "keyword_argument"
            && argument
                .child_by_field_name("name")
                .is_some_and(|key| node_text(text, key) == name)
    })
}

pub(super) fn keyword_string(text: &str, call: Node<'_>, name: &str) -> String {
    keyword_node_text(text, call, name)
        .and_then(|node| node.child_by_field_name("value").or(Some(node)))
        .and_then(|node| super::super::super::common::python_string_value(text, node))
        .unwrap_or_default()
}

pub(super) fn positional_arguments(call: Node<'_>) -> Vec<Node<'_>> {
    call.child_by_field_name("arguments")
        .into_iter()
        .flat_map(|arguments| named_children(arguments))
        .filter(|argument| argument.kind() != "keyword_argument")
        .collect()
}

fn decorator_call(node: Node<'_>) -> Option<Node<'_>> {
    let mut current = node;
    loop {
        match current.kind() {
            "call" => return Some(current),
            "decorator" | "parenthesized_expression" => {
                current = named_children(current).into_iter().next()?;
            }
            _ => return None,
        }
    }
}
