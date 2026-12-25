use super::super::error_finding;
use crate::checks::boundaries::data_flow::common::{first_named_child, push_line, unwrap_nodes};
use crate::clients::literals::string_content;
use crate::reports::findings::Finding;
use crate::syntax::calls::callee_of;
use crate::syntax::fields::{child_by_field_id, field_ids};
use crate::syntax::parsing::{compact_text, owned_nodes};
use crate::syntax::{FUNCTION_KINDS, ParsedFile, named_children};
use rustc_hash::FxHashSet;
use tree_sitter::Node;

const ROUTE_PARAM_OBJECTS: &[&str] = &["req.params", "req.query", "request.params", "request.query", "params"];
const ROUTE_PARAM_CALLS: &[&str] = &["c.req.param", "c.req.query", "ctx.req.param", "ctx.req.query"];
const TRAVERSAL_FIX: &str =
    "resolve the path and verify containment with startsWith(), path.relative(), or path.isAbsolute()";
const ROUTE_PARAM_PREFIXES: &[&str] = &["req.", "request.", "params."];
const PATH_MODULE_SPECIFIERS: &[&str] = &["path", "node:path"];
const PATH_JOIN_METHODS: &[&str] = &["join", "resolve"];
fn unwrap_await(node: Option<Node<'_>>) -> Option<Node<'_>> {
    unwrap_nodes(
        node,
        &["await_expression", "parenthesized_expression"],
        first_named_child,
        false,
    )
}
fn is_route_param_expr(parsed: &ParsedFile, node: Option<Node<'_>>) -> bool {
    let Some(expr) = unwrap_await(node) else { return false };
    let kind = parsed.kind_of(expr);
    if matches!(kind, "member_expression" | "subscript_expression") {
        let obj = child_by_field_id(expr, field_ids(parsed.language).object);
        return ROUTE_PARAM_OBJECTS.contains(&compact_text(&parsed.text, obj).as_ref());
    }
    kind == "call_expression" && ROUTE_PARAM_CALLS.contains(&callee_of(&parsed.text, expr).as_ref())
}
fn is_route_param_source(parsed: &ParsedFile, node: Option<Node<'_>>) -> bool {
    unwrap_await(node).is_some_and(|expression| {
        let text = compact_text(&parsed.text, Some(expression));
        ROUTE_PARAM_OBJECTS.contains(&text.as_ref()) || is_route_param_expr(parsed, Some(expression))
    })
}
fn pattern_binding(parsed: &ParsedFile, pattern: Node<'_>) -> Vec<String> {
    let value_id = field_ids(parsed.language).value;
    named_children(pattern)
        .into_iter()
        .filter_map(|child| {
            let target = if parsed.kind_of(child) == "pair_pattern" {
                child_by_field_id(child, value_id)
            } else {
                Some(child)
            }?;
            matches!(
                parsed.kind_of(target),
                "shorthand_property_identifier_pattern" | "identifier"
            )
            .then(|| parsed.node_text(target).to_string())
        })
        .collect()
}
fn is_containment_tail(tail: &str, receiver: &str, param_vars: &FxHashSet<String>) -> bool {
    if matches!(tail, "relative" | "isAbsolute") {
        return true;
    }
    tail == "startsWith"
        && !param_vars.contains(receiver)
        && !ROUTE_PARAM_PREFIXES.iter().any(|prefix| receiver.starts_with(prefix))
}
fn has_script_containment(parsed: &ParsedFile, function: Node<'_>, param_vars: &FxHashSet<String>) -> bool {
    for node in owned_nodes(function, FUNCTION_KINDS) {
        if parsed.kind_of(node) != "call_expression" {
            continue;
        }
        let callee = callee_of(&parsed.text, node);
        let (receiver, tail) = callee.rsplit_once('.').unwrap_or(("", callee.as_ref()));
        if is_containment_tail(tail, receiver, param_vars) {
            return true;
        }
    }
    false
}
fn arg_uses_route_param(parsed: &ParsedFile, arg: Node<'_>, param_vars: &FxHashSet<String>) -> Option<String> {
    if is_route_param_expr(parsed, Some(arg)) {
        return Some(compact_text(&parsed.text, Some(arg)).to_string());
    }
    if parsed.kind_of(arg) != "identifier" {
        return None;
    }
    let name = parsed.node_text(arg);
    param_vars.contains(name).then(|| name.to_string())
}
fn record_param_declarator(parsed: &ParsedFile, node: Node<'_>, param_vars: &mut FxHashSet<String>) {
    let ids = field_ids(parsed.language);
    if parsed.kind_of(node) != "variable_declarator"
        || !is_route_param_source(parsed, child_by_field_id(node, ids.value))
    {
        return;
    }
    let Some(name_node) = child_by_field_id(node, ids.name) else {
        return;
    };
    let name_kind = parsed.kind_of(name_node);
    if name_kind == "identifier" {
        param_vars.insert(parsed.node_text(name_node).to_string());
    } else if name_kind == "object_pattern" {
        param_vars.extend(pattern_binding(parsed, name_node));
    }
}
fn join_hit(
    parsed: &ParsedFile,
    node: Node<'_>,
    param_vars: &FxHashSet<String>,
    imported_fns: &FxHashSet<String>,
) -> Option<String> {
    if parsed.kind_of(node) != "call_expression" {
        return None;
    }
    let callee = callee_of(&parsed.text, node);
    let is_join = matches!(callee.as_ref(), "path.join" | "path.resolve") || imported_fns.contains(callee.as_ref());
    if !is_join {
        return None;
    }
    let args: Vec<Node<'_>> = child_by_field_id(node, field_ids(parsed.language).arguments)
        .map(named_children)
        .unwrap_or_default();
    args.into_iter()
        .find_map(|arg| arg_uses_route_param(parsed, arg, param_vars))
}
fn collect_joins<'tree>(
    parsed: &ParsedFile,
    function: Node<'tree>,
    imported_fns: &FxHashSet<String>,
) -> (Vec<(Node<'tree>, String)>, FxHashSet<String>) {
    let mut param_vars: FxHashSet<String> = FxHashSet::default();
    let mut joins: Vec<(Node<'tree>, String)> = Vec::new();
    for node in owned_nodes(function, FUNCTION_KINDS) {
        record_param_declarator(parsed, node, &mut param_vars);
        if let Some(hit) = join_hit(parsed, node, &param_vars, imported_fns) {
            joins.push((node, hit));
        }
    }
    (joins, param_vars)
}
fn scan_fn_path_joins(
    parsed: &ParsedFile,
    function: Node<'_>,
    imported_fns: &FxHashSet<String>,
    reported: &mut Vec<usize>,
    findings: &mut Vec<Finding>,
) {
    let (joins, param_vars) = collect_joins(parsed, function, imported_fns);
    if joins.is_empty() || has_script_containment(parsed, function, &param_vars) {
        return;
    }
    for (node, hit) in joins {
        let message = format!("unvalidated path join with route parameter '{hit}'; {TRAVERSAL_FIX}");
        push_line(findings, reported, error_finding(parsed, node, message));
    }
}
fn mentions_route_input(text: &str) -> bool {
    text.contains("params") || text.contains("query") || text.contains("req.param")
}
pub(super) fn scan_script_paths(parsed: &ParsedFile, findings: &mut Vec<Finding>) {
    let imported_fns = imported_path_fns(parsed);
    let mut reported: Vec<usize> = Vec::new();
    for function in parsed.nodes_of(FUNCTION_KINDS) {
        let fn_text = parsed.text_of(Some(function)).unwrap_or("");
        if !fn_text.contains("join") && !fn_text.contains("resolve") {
            continue;
        }
        if mentions_route_input(fn_text) {
            scan_fn_path_joins(parsed, function, &imported_fns, &mut reported, findings);
        }
    }
}
fn path_specifier_alias(parsed: &ParsedFile, spec: Node<'_>) -> Option<String> {
    if parsed.kind_of(spec) != "import_specifier" {
        return None;
    }
    let ids = field_ids(parsed.language);
    let imported = parsed.text_of(child_by_field_id(spec, ids.name))?;
    if !PATH_JOIN_METHODS.contains(&imported) {
        return None;
    }
    let alias = parsed.text_of(child_by_field_id(spec, ids.alias)).unwrap_or(imported);
    Some(alias.to_string())
}
pub(super) fn imported_path_fns(parsed: &ParsedFile) -> FxHashSet<String> {
    let source_id = field_ids(parsed.language).source;
    parsed
        .nodes_of(&["import_statement"])
        .into_iter()
        .filter(|statement| {
            string_content(parsed, child_by_field_id(*statement, source_id))
                .is_some_and(|source| PATH_MODULE_SPECIFIERS.contains(&source.as_str()))
        })
        .flat_map(|statement| owned_nodes(statement, FUNCTION_KINDS))
        .filter_map(|spec| path_specifier_alias(parsed, spec))
        .collect()
}
