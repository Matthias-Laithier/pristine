mod factories;

use tree_sitter::Node;

use crate::checks::boundaries::backend::common::{
    Finding, Language, ParsedFile, RESOURCES_CHECK_ID, error, line_of, sorted,
};
use crate::checks::boundaries::backend::rust_support::{RouteContext, RustScopes, callee, in_loop_body, in_test_scope};
use crate::syntax::parsing::typed_subtree_nodes;
use factories::{heavy_label, prefilter_matches};

const LOOPS: &[&str] = &["for_expression", "while_expression", "loop_expression"];
const STARTUP_NAMES: &[&str] = &["main", "new", "startup", "bootstrap", "setup", "init", "initialize"];
const LAZY_TYPES: &[&str] = &["LazyLock", "OnceLock", "OnceCell", "Lazy"];
const LAZY_CALLS: &[&str] = &["LazyLock::new", "Lazy::new", ".get_or_init", ".get_or_try_init"];

#[derive(Clone, Copy)]
enum Place {
    Loop,
    Route,
}

pub fn check_rust_resources(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.language != Language::Rust || parsed.is_test || !parsed.text.contains("::") || !prefilter_matches(parsed)
    {
        return Vec::new();
    }
    let scopes = RustScopes::from(parsed);
    let routes = RouteContext::new(parsed);
    let findings = typed_subtree_nodes(parsed.root(), &["call_expression"])
        .into_iter()
        .filter_map(|call| resource_finding(parsed, call, &scopes, &routes))
        .collect();
    sorted(findings)
}

fn resource_finding(
    parsed: &ParsedFile,
    call: Node<'_>,
    scopes: &RustScopes,
    routes: &RouteContext<'_>,
) -> Option<Finding> {
    let label = heavy_label(parsed, call, scopes)?;
    if in_test_scope(parsed, call) {
        return None;
    }
    let place = resource_place(parsed, call, routes)?;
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

fn in_lazy_init(parsed: &ParsedFile, node: Node<'_>) -> bool {
    std::iter::successors(Some(node), |current| current.parent()).any(|current| {
        let lazy_type = matches!(current.kind(), "static_item" | "const_item")
            && LAZY_TYPES.iter().any(|ty| parsed.node_text(current).contains(ty));
        let lazy_call = current.kind() == "call_expression" && {
            let name = callee(parsed, current);
            LAZY_CALLS.iter().any(|suffix| name.ends_with(suffix))
        };
        lazy_type || lazy_call
    })
}

fn resource_place(parsed: &ParsedFile, call: Node<'_>, routes: &RouteContext<'_>) -> Option<Place> {
    if in_lazy_init(parsed, call) {
        return None;
    }
    let mut current = call.parent();
    let mut in_loop = false;
    while let Some(node) = current {
        if matches!(node.kind(), "function_item" | "closure_expression") {
            return scope_place(parsed, node, in_loop, routes);
        }
        in_loop |= LOOPS.contains(&node.kind()) && in_loop_body(node, call);
        current = node.parent();
    }
    in_loop.then_some(Place::Loop)
}

fn scope_place(parsed: &ParsedFile, scope: Node<'_>, in_loop: bool, routes: &RouteContext<'_>) -> Option<Place> {
    let is_route = match scope.kind() {
        "function_item" => routes.is_route_function(parsed, scope),
        "closure_expression" => routes.is_route_closure(parsed, scope),
        _ => false,
    };
    if is_route {
        return Some(if in_loop { Place::Loop } else { Place::Route });
    }
    if in_loop && !startup_function(parsed, scope) {
        return Some(Place::Loop);
    }
    None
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
