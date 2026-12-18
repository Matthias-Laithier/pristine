use tree_sitter::Node;

use super::super::common::{Finding, Language, ParsedFile, RESOURCES_CHECK_ID, error, line_of, sorted};
use super::super::rust_support::{
    callee, compact, function_node, has_import, in_loop_body, in_test_scope, path_matches,
};
use crate::syntax::parsing::is_async;

const PREFILTER: &[&str] = &[
    "reqwest::Client",
    "ClientBuilder",
    "PgPoolOptions",
    "MySqlPoolOptions",
    "SqlitePoolOptions",
    "redis::Client",
    "PoolOptions",
];
const HEAVYWEIGHT: &[&str] = &[
    "reqwest::Client::new",
    "reqwest::Client::builder",
    "ClientBuilder::new",
    "PgPoolOptions::new",
    "MySqlPoolOptions::new",
    "SqlitePoolOptions::new",
    "PoolOptions::new",
    "redis::Client::open",
];
const LOOPS: &[&str] = &["for_expression", "while_expression", "loop_expression"];
const ROUTE_METHODS: &[&str] = &["get", "post", "put", "patch", "delete"];
const EXTRACTORS: &[&str] = &["State<", "Json<", "Path<", "Query<", "HttpRequest"];
const STARTUP_NAMES: &[&str] = &["main", "new", "startup", "bootstrap", "setup", "init", "initialize"];

#[derive(Clone, Copy)]
enum Place {
    Loop,
    Route,
}

pub fn check_rust_resources(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.language != Language::Rust || parsed.is_test || !PREFILTER.iter().any(|token| parsed.text.contains(token))
    {
        return Vec::new();
    }
    let findings = parsed
        .nodes_of(&["call_expression"])
        .into_iter()
        .filter_map(|call| resource_finding(parsed, call))
        .collect();
    sorted(findings)
}

fn heavy_label(parsed: &ParsedFile, call: Node<'_>) -> Option<String> {
    let function = function_node(call)?;
    let raw = parsed.node_text(function);
    if !raw.contains("Client") && !raw.contains("PoolOptions") {
        return None;
    }
    let label = callee(parsed, call);
    if HEAVYWEIGHT.iter().any(|target| path_matches(&label, target)) {
        return Some(label);
    }
    let reqwest = matches!(label.as_str(), "Client::new" | "Client::builder");
    let redis = label == "Client::open";
    ((reqwest && has_import(parsed, &["reqwest"])) || (redis && has_import(parsed, &["redis"]))).then_some(label)
}

fn resource_finding(parsed: &ParsedFile, call: Node<'_>) -> Option<Finding> {
    let label = heavy_label(parsed, call)?;
    if in_test_scope(parsed, call) {
        return None;
    }
    let place = resource_place(parsed, call)?;
    let message = match place {
        Place::Loop => format!(
            "heavyweight resource '{label}()' constructed inside a loop; construct once outside the loop or at startup and reuse it"
        ),
        Place::Route => format!(
            "heavyweight resource '{label}()' constructed inside an HTTP route handler; construct once at startup and inject or share it"
        ),
    };
    Some(error(parsed, line_of(call), RESOURCES_CHECK_ID, message))
}

fn in_lazy_lock(parsed: &ParsedFile, node: Node<'_>) -> bool {
    std::iter::successors(Some(node), |current| current.parent()).any(|current| {
        let lazy_type =
            matches!(current.kind(), "static_item" | "const_item") && parsed.node_text(current).contains("LazyLock");
        let lazy_call = current.kind() == "call_expression" && callee(parsed, current).ends_with("LazyLock::new");
        lazy_type || lazy_call
    })
}

fn resource_place(parsed: &ParsedFile, call: Node<'_>) -> Option<Place> {
    if in_lazy_lock(parsed, call) {
        return None;
    }
    let mut current = call.parent();
    let mut in_loop = false;
    while let Some(node) = current {
        if matches!(node.kind(), "function_item" | "closure_expression") {
            return scope_place(parsed, node, in_loop);
        }
        in_loop |= LOOPS.contains(&node.kind()) && in_loop_body(node, call);
        current = node.parent();
    }
    in_loop.then_some(Place::Loop)
}

fn scope_place(parsed: &ParsedFile, scope: Node<'_>, in_loop: bool) -> Option<Place> {
    if scope.kind() == "function_item" && is_route_function(parsed, scope) {
        return Some(if in_loop { Place::Loop } else { Place::Route });
    }
    if in_loop && !startup_function(parsed, scope) {
        return Some(Place::Loop);
    }
    None
}

fn route_attribute(parsed: &ParsedFile, attribute: Node<'_>) -> bool {
    let text = compact(parsed, Some(attribute));
    let Some(inner) = text
        .strip_prefix("#[")
        .or_else(|| text.strip_prefix("#!["))
        .and_then(|text| text.strip_suffix(']'))
    else {
        return false;
    };
    let name = inner.split('(').next().unwrap_or(inner);
    name.rsplit("::")
        .next()
        .is_some_and(|name| ROUTE_METHODS.contains(&name))
}

fn has_route_attribute(parsed: &ParsedFile, function: Node<'_>) -> bool {
    let mut sibling = function.prev_named_sibling();
    while let Some(node) = sibling {
        match node.kind() {
            "attribute_item" | "attributes" if route_attribute(parsed, node) => return true,
            "attribute_item" | "attributes" | "line_comment" | "block_comment" | "doc_comment" => {}
            _ => break,
        }
        sibling = node.prev_named_sibling();
    }
    false
}

fn is_route_function(parsed: &ParsedFile, function: Node<'_>) -> bool {
    if has_route_attribute(parsed, function) {
        return true;
    }
    if !is_async(function) {
        return false;
    }
    function.child_by_field_name("parameters").is_some_and(|parameters| {
        let text = compact(parsed, Some(parameters));
        EXTRACTORS.iter().any(|extractor| text.contains(extractor))
    })
}

fn startup_function(parsed: &ParsedFile, scope: Node<'_>) -> bool {
    if scope.kind() != "function_item" {
        return false;
    }
    let Some(name) = scope.child_by_field_name("name").map(|name| parsed.node_text(name)) else {
        return false;
    };
    if STARTUP_NAMES.contains(&name) {
        return true;
    }
    let lower = name.to_ascii_lowercase();
    lower.contains("startup")
        || lower.contains("bootstrap")
        || (["build_", "create_", "make_", "new_", "setup_", "init_"]
            .iter()
            .any(|prefix| lower.starts_with(prefix))
            && ["app", "service", "client", "pool"]
                .iter()
                .any(|part| lower.contains(part)))
}
