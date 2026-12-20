use std::borrow::Cow;
use std::sync::LazyLock;

use regex::Regex;
use tree_sitter::Node;

use crate::syntax::parsing::compact_str;
use crate::syntax::{Language, ParsedFile, kind_id_for};

const METHODS: &[&str] = &["get", "post", "put", "patch", "delete"];
static ROUTE_PARAM_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?:\$\{[^}]+\}|\{[^}]+\}|\[[^\]]+\])").ok());
static REPEATED_SLASH_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"/+").ok());

pub(crate) fn norm_route(parts: &[&str]) -> String {
    let mut route = parts
        .iter()
        .filter(|part| !part.is_empty())
        .map(|part| part.split('?').next().unwrap_or("").trim_matches('/'))
        .collect::<Vec<_>>()
        .join("/");
    if let Some(pattern) = ROUTE_PARAM_RE.as_ref() {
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

pub(super) fn string_value(parsed: &ParsedFile, node: Node<'_>) -> Option<String> {
    if !matches!(node.kind(), "string_literal" | "raw_string_literal") {
        return None;
    }
    let raw = parsed.node_text(node);
    let quote = raw.find('"')?;
    let hashes = raw[..quote].bytes().filter(|byte| *byte == b'#').count();
    let end = raw.len().checked_sub(1 + hashes)?;
    raw.get(quote + 1..end)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

pub(super) fn compact(parsed: &ParsedFile, node: Node<'_>) -> String {
    parsed
        .node_text(node)
        .chars()
        .filter(|character| !character.is_whitespace())
        .collect()
}

pub(super) fn argument<'a>(call: Node<'a>, index: usize) -> Option<Node<'a>> {
    let arguments = call.child_by_field_name("arguments")?;
    (index < arguments.named_child_count())
        .then(|| arguments.named_child(index as u32))
        .flatten()
}

pub(super) fn call_name<'a>(parsed: &'a ParsedFile, call: Node<'_>) -> Option<Cow<'a, str>> {
    static FIELD_EXPR: LazyLock<u16> = LazyLock::new(|| kind_id_for(Language::Rust, "field_expression"));
    let function = call.child_by_field_name("function")?;
    if function.kind_id() == *FIELD_EXPR {
        return parsed.text_of(function.child_by_field_name("field")).map(Cow::Borrowed);
    }
    Some(compact_str(parsed.node_text(function)))
}

pub(super) fn path_argument(parsed: &ParsedFile, call: Node<'_>) -> Option<String> {
    string_value(parsed, argument(call, 0)?).filter(|path| path.starts_with('/'))
}

pub(super) fn scope_path_argument(parsed: &ParsedFile, call: Node<'_>) -> Option<String> {
    string_value(parsed, argument(call, 0)?)
}

pub(super) fn is_unresolved_mount_call_named(parsed: &ParsedFile, call: Node<'_>, name: &str) -> bool {
    match name {
        "nest" | "mount" => argument(call, 1).is_some() && path_argument(parsed, call).is_none(),
        "scope" | "web::scope" | "actix_web::web::scope" => {
            argument(call, 0).is_some_and(|arg| arg.kind() != "closure_expression")
                && scope_path_argument(parsed, call).is_none()
        }
        _ => false,
    }
}

pub(super) fn http_method(name: &str) -> Option<String> {
    let short = name.rsplit("::").next().unwrap_or(name);
    METHODS.contains(&short).then(|| short.to_ascii_uppercase())
}

pub(super) fn receiver_call<'a>(call: Node<'a>) -> Option<Node<'a>> {
    call.child_by_field_name("function")
        .filter(|function| function.kind() == "field_expression")
        .and_then(|function| function.child_by_field_name("value"))
        .filter(|value| value.kind() == "call_expression")
}

fn rust_params(part: &str) -> String {
    part.split('/')
        .map(|segment| {
            let colon = segment.starts_with(':') && segment.len() > 1;
            let angle = segment.starts_with('<') && segment.ends_with('>') && segment.len() > 2;
            if colon || angle { "{}" } else { segment }
        })
        .collect::<Vec<_>>()
        .join("/")
}

pub(super) fn normalize(parts: &[&str]) -> String {
    let owned: Vec<String> = parts.iter().map(|part| rust_params(part)).collect();
    let refs: Vec<&str> = owned.iter().map(String::as_str).collect();
    norm_route(&refs)
}

fn enclosing_call_prefixes(parsed: &ParsedFile, parent: Node<'_>, child: Node<'_>) -> Option<Vec<String>> {
    let in_args = parent.kind() == "call_expression"
        && parent.child_by_field_name("arguments").map(|args| args.id()) == Some(child.id());
    if !in_args {
        return Some(Vec::new());
    }
    match call_name(parsed, parent).as_deref() {
        Some("nest") => path_argument(parsed, parent).map(|prefix| vec![prefix]),
        Some("service") => scope_prefixes(parsed, parent),
        _ => Some(Vec::new()),
    }
}

fn enclosing_prefixes(parsed: &ParsedFile, node: Node<'_>) -> Option<Vec<String>> {
    let mut groups: Vec<Vec<String>> = vec![scope_prefixes(parsed, node)?];
    let mut child = node;
    while let Some(parent) = child.parent() {
        let prefixes = enclosing_call_prefixes(parsed, parent, child)?;
        if !prefixes.is_empty() {
            groups.push(prefixes);
        }
        child = parent;
    }
    Some(groups.into_iter().rev().flatten().collect())
}

fn scope_prefixes(parsed: &ParsedFile, call: Node<'_>) -> Option<Vec<String>> {
    let mut prefixes = Vec::new();
    for node in std::iter::successors(Some(call), |node| receiver_call(*node)) {
        let is_scope = call_name(parsed, node)
            .as_deref()
            .is_some_and(|name| name == "scope" || name.ends_with("::scope"));
        if is_scope {
            prefixes.push(scope_path_argument(parsed, node)?);
        }
    }
    prefixes.reverse();
    Some(prefixes)
}

pub(super) fn combined_prefix(parsed: &ParsedFile, call: Node<'_>) -> Option<String> {
    enclosing_prefixes(parsed, call).map(|parts| parts.join("/"))
}
