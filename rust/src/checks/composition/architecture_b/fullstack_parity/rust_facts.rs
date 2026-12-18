use tree_sitter::Node;

use super::mounts::{BackendRoute, RUST_SIGNALS, RustFacts};
use super::python_facts::norm_route;
use crate::checks::boundaries::execution_b::rust_safety::is_in_rust_test_scope;
use crate::files::is_test_path;
use crate::syntax::{Language, ParsedFile, line_of, named_children, named_subtree};

const METHODS: &[&str] = &["get", "post", "put", "patch", "delete"];
fn is_test_file(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    is_test_path(path) || name == "tests.rs" || name == "tests_support.rs" || name.ends_with("_tests.rs")
}

fn string_value(parsed: &ParsedFile, node: Node<'_>) -> Option<String> {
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

fn compact(parsed: &ParsedFile, node: Node<'_>) -> String {
    parsed
        .node_text(node)
        .chars()
        .filter(|character| !character.is_whitespace())
        .collect()
}

fn argument<'a>(call: Node<'a>, index: usize) -> Option<Node<'a>> {
    let arguments = call.child_by_field_name("arguments")?;
    (index < arguments.named_child_count())
        .then(|| arguments.named_child(index as u32))
        .flatten()
}

fn call_name(parsed: &ParsedFile, call: Node<'_>) -> Option<String> {
    let function = call.child_by_field_name("function")?;
    if function.kind() == "field_expression" {
        return parsed
            .text_of(function.child_by_field_name("field"))
            .map(str::to_string);
    }
    Some(compact(parsed, function))
}

fn path_argument(parsed: &ParsedFile, call: Node<'_>) -> Option<String> {
    string_value(parsed, argument(call, 0)?).filter(|path| path.starts_with('/'))
}

fn is_http_method(name: &str) -> bool {
    METHODS.contains(&name.rsplit("::").next().unwrap_or(name))
}

fn http_handler(parsed: &ParsedFile, handler: Node<'_>) -> bool {
    if handler.kind() != "call_expression" {
        return false;
    }
    let Some(function) = handler.child_by_field_name("function") else {
        return false;
    };
    let name = if function.kind() == "field_expression" {
        function.child_by_field_name("field")
    } else {
        Some(function)
    };
    name.is_some_and(|node| is_http_method(&compact(parsed, node)))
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

fn normalize(parts: &[&str]) -> String {
    let owned: Vec<String> = parts.iter().map(|part| rust_params(part)).collect();
    let refs: Vec<&str> = owned.iter().map(String::as_str).collect();
    norm_route(&refs)
}

fn nest_prefixes(parsed: &ParsedFile, node: Node<'_>) -> String {
    let mut prefixes: Vec<String> = std::iter::successors(node.parent(), |current| current.parent())
        .filter(|ancestor| {
            ancestor.kind() == "call_expression" && call_name(parsed, *ancestor).as_deref() == Some("nest")
        })
        .filter_map(|ancestor| path_argument(parsed, ancestor))
        .collect();
    prefixes.reverse();
    prefixes.join("/")
}

fn make_route(parsed: &ParsedFile, node: Node<'_>, raw: &str, nested: bool) -> BackendRoute {
    let prefix = if nested {
        nest_prefixes(parsed, node)
    } else {
        String::new()
    };
    BackendRoute {
        path: normalize(&[&prefix, raw]),
    }
}

fn axum_route(parsed: &ParsedFile, call: Node<'_>) -> Option<BackendRoute> {
    let raw = path_argument(parsed, call)?;
    let handler = argument(call, 1)?;
    http_handler(parsed, handler).then(|| make_route(parsed, call, &raw, true))
}

fn attribute_route(parsed: &ParsedFile, node: Node<'_>) -> Option<BackendRoute> {
    let attribute = named_children(node)
        .into_iter()
        .find(|child| child.kind() == "attribute")?;
    let name = named_children(attribute).into_iter().next()?;
    if !is_http_method(&compact(parsed, name)) {
        return None;
    }
    let arguments = attribute.child_by_field_name("arguments")?;
    let raw = named_subtree(arguments)
        .into_iter()
        .find_map(|child| string_value(parsed, child))?;
    raw.starts_with('/').then(|| make_route(parsed, node, &raw, false))
}

fn call_route(parsed: &ParsedFile, call: Node<'_>) -> Option<BackendRoute> {
    let name = call_name(parsed, call)?;
    if name == "route" {
        return axum_route(parsed, call);
    }
    if name.ends_with("web::resource") {
        return path_argument(parsed, call).map(|raw| make_route(parsed, call, &raw, false));
    }
    None
}

fn route_fact(parsed: &ParsedFile, node: Node<'_>) -> Option<BackendRoute> {
    match node.kind() {
        "attribute_item" => attribute_route(parsed, node),
        "call_expression" => call_route(parsed, node),
        _ => None,
    }
}

fn env_fact(parsed: &ParsedFile, call: Node<'_>) -> Option<(String, usize, String)> {
    let name = call_name(parsed, call)?;
    let name = name.strip_prefix("::").unwrap_or(&name);
    if name != "env::var" && name != "std::env::var" {
        return None;
    }
    let raw = string_value(parsed, argument(call, 0)?)?;
    Some((raw.clone(), line_of(call), raw))
}

fn in_test_scope(parsed: &ParsedFile, node: Node<'_>) -> bool {
    let target = if node.kind() == "attribute_item" {
        std::iter::successors(node.next_sibling(), |next| next.next_sibling())
            .find(|next| !matches!(next.kind(), "attribute_item" | "line_comment" | "block_comment"))
            .unwrap_or(node)
    } else {
        node
    };
    if is_in_rust_test_scope(parsed, target) || is_in_rust_test_scope(parsed, node) {
        return true;
    }
    std::iter::successors(Some(target), |current| current.parent()).any(|current| {
        current.kind() == "mod_item" && parsed.text_of(current.child_by_field_name("name")) == Some("tests")
    })
}

pub(super) fn analyze_rust(path: &str, text: &str) -> Option<RustFacts> {
    if !RUST_SIGNALS.split('|').any(|marker| text.contains(marker)) || is_test_file(path) {
        return None;
    }
    let parsed = ParsedFile::parse(path.to_string(), Language::Rust, text.to_string(), false).ok()?;
    let mut facts = RustFacts::default();
    for node in parsed.all_named_nodes() {
        if in_test_scope(&parsed, node) {
            continue;
        }
        facts.routes.extend(route_fact(&parsed, node));
        if node.kind() == "call_expression"
            && let Some((key, line, raw)) = env_fact(&parsed, node)
        {
            facts.settings.env_keys.entry(key).or_insert((line, raw));
        }
    }
    (!facts.routes.is_empty() || !facts.settings.env_keys.is_empty()).then_some(facts)
}
