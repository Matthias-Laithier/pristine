use tree_sitter::Node;

use super::sqlx_queries::chain_root_sqlx_query;
use crate::checks::boundaries::backend::common::{Finding, LOOPS_CHECK_ID, ParsedFile, line_of, warning};
use crate::checks::boundaries::backend::rust_support::{
    RouteContext, RustBindings, RustScopes, call_arguments, first_string, function_node, in_loop_body, in_test_scope,
    method,
};

const LOOPS: &[&str] = &["for_expression", "while_expression"];
const SQL_BOUND_MARKERS: &[&str] = &[
    "LIMIT",
    "FETCH FIRST",
    "FETCH NEXT",
    "TOP ",
    "WHERE",
    "COUNT(",
    "SUM(",
    "MIN(",
    "MAX(",
    "AVG(",
];
const DIESEL_BOUNDS: &[&str] = &[".limit(", ".filter(", ".find("];

pub(super) fn route_materialization_findings(parsed: &ParsedFile, scopes: &RustScopes) -> Vec<Finding> {
    let check_sqlx = scopes.any_has_root(&["sqlx"]) && parsed.text.contains("fetch_all");
    let check_diesel = scopes.any_has_root(&["diesel", "diesel_async"]) && parsed.text.contains(".load");
    if !check_sqlx && !check_diesel {
        return Vec::new();
    }
    let routes = RouteContext::new(parsed);
    parsed
        .nodes_of(&["call_expression"])
        .into_iter()
        .filter_map(|call| materialization_finding(parsed, call, &routes, scopes.for_node(call)))
        .collect()
}

fn materialization_finding(
    parsed: &ParsedFile,
    call: Node<'_>,
    routes: &RouteContext<'_>,
    bindings: &RustBindings,
) -> Option<Finding> {
    if in_test_scope(parsed, call) || in_any_loop(call) || !in_route_scope(parsed, call, routes) {
        return None;
    }
    let name = method(parsed, call)?;
    if bindings.has_root(&["sqlx"]) && name == "fetch_all" && is_unbounded_sqlx_select(parsed, call, bindings) {
        return Some(warning(
            parsed,
            line_of(call),
            LOOPS_CHECK_ID,
            "unbounded SQLx 'fetch_all()' SELECT without WHERE or LIMIT in an HTTP route handler; add a LIMIT or pagination",
        ));
    }
    if bindings.has_root(&["diesel", "diesel_async"]) && name == "load" && is_unbounded_diesel_load(parsed, call) {
        return Some(warning(
            parsed,
            line_of(call),
            LOOPS_CHECK_ID,
            "unbounded Diesel '.load()' without .limit() or .filter() in an HTTP route handler; add a limit or pagination",
        ));
    }
    None
}

fn in_any_loop(node: Node<'_>) -> bool {
    let mut current = node.parent();
    while let Some(parent) = current {
        if matches!(parent.kind(), "function_item" | "closure_expression") {
            return false;
        }
        if LOOPS.contains(&parent.kind()) && in_loop_body(parent, node) {
            return true;
        }
        current = parent.parent();
    }
    false
}

fn in_route_scope(parsed: &ParsedFile, node: Node<'_>, routes: &RouteContext<'_>) -> bool {
    let mut current = node.parent();
    while let Some(parent) = current {
        match parent.kind() {
            "function_item" => return routes.is_route_function(parsed, parent),
            "closure_expression" => return routes.is_route_closure(parsed, parent),
            _ => current = parent.parent(),
        }
    }
    false
}

fn is_unbounded_sqlx_select(parsed: &ParsedFile, call: Node<'_>, bindings: &RustBindings) -> bool {
    let Some(root) = chain_root_sqlx_query(parsed, call, bindings) else {
        return false;
    };
    let Some(sql) = first_string(parsed, root) else {
        return false;
    };
    let upper = sql.trim_start().to_ascii_uppercase();
    let is_select = upper.starts_with("SELECT ") || upper.starts_with("SELECT\n") || upper.starts_with("SELECT\t");
    is_select && !SQL_BOUND_MARKERS.iter().any(|marker| upper.contains(marker))
}

fn is_unbounded_diesel_load(parsed: &ParsedFile, call: Node<'_>) -> bool {
    let args = call_arguments(call);
    let Some(&first) = args.first() else {
        return false;
    };
    if parsed.node_text(first).contains("Ordering::") {
        return false;
    }
    let Some(function) = function_node(call) else {
        return false;
    };
    let receiver_text = parsed.text_of(function.child_by_field_name("value")).unwrap_or("");
    receiver_text.contains("::table") && !DIESEL_BOUNDS.iter().any(|bound| receiver_text.contains(bound))
}
