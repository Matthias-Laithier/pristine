use rustc_hash::FxHashSet;
use tree_sitter::Node;

use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::{owned_nodes, subtree_nodes};
use crate::syntax::{ParsedFile, line_of};

use super::common::{Names, callee, children, finding, sorted, tail, text};

pub const CHECK_ID: &str = "SAFE-32";
const LOOP_KINDS: &[&str] = &["for_statement", "for_in_statement", "while_statement"];
const SCRIPT_STOP: &[&str] = &[
    "function_definition",
    "function_declaration",
    "generator_function_declaration",
    "method_definition",
    "lambda",
    "arrow_function",
    "function_expression",
    "generator_function",
    "for_statement",
    "for_in_statement",
    "while_statement",
];
const PRISMA_METHODS: &[&str] = &[
    "findUnique",
    "findUniqueOrThrow",
    "findFirst",
    "findFirstOrThrow",
    "findMany",
    "count",
    "aggregate",
];
const SQL_RECEIVERS: &[&str] = &["pool", "client", "db", "tx", "conn", "connection"];
const REDIS_METHODS: &[&str] = &["get", "hget", "hgetall", "exists", "smembers", "mget"];
const DRIZZLE_PREFIXES: &[&str] = &["db.select(", "tx.select(", "this.db.select(", "this.tx.select("];
const FETCH_CALLEES: &[&str] = &["fetch", "globalThis.fetch", "window.fetch"];
const ROUTE_PATH_PARTS: &[&str] = &[
    "api",
    "route",
    "routes",
    "controller",
    "controllers",
    "handler",
    "handlers",
    "endpoint",
    "endpoints",
];
const HTTP_HANDLER_NAMES: &[&str] = &["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"];
const ROUTER_METHODS: &[&str] = &["get", "post", "put", "patch", "delete", "all", "use"];

fn is_bound_id(item: Node<'_>) -> bool {
    if !matches!(item.kind(), "identifier" | "shorthand_property_identifier_pattern") {
        return false;
    }
    item.parent()
        .is_none_or(|parent| parent.kind() != "pair_pattern" || parent.child_by_field_name("key") != Some(item))
}

fn collect_bound_ids<'a>(parsed: &'a ParsedFile, node: Option<Node<'_>>) -> Names<'a> {
    let Some(node) = node else {
        return Names::default();
    };
    subtree_nodes(node)
        .into_iter()
        .filter(|item| is_bound_id(*item) && parsed.node_text(*item) != "_")
        .map(|item| parsed.node_text(item))
        .collect()
}

fn while_body_vars<'a>(parsed: &'a ParsedFile, body: Option<Node<'_>>) -> Names<'a> {
    let Some(body) = body else {
        return Names::default();
    };
    let mut names = Names::default();
    for statement in children(body) {
        if !matches!(statement.kind(), "lexical_declaration" | "variable_declaration") {
            continue;
        }
        for declaration in children(statement) {
            if declaration.kind() == "variable_declarator" {
                names.extend(collect_bound_ids(parsed, declaration.child_by_field_name("name")));
            }
        }
    }
    names
}

fn loop_vars<'a>(parsed: &'a ParsedFile, loop_node: Node<'_>) -> Names<'a> {
    if loop_node.kind() == "for_in_statement" {
        return collect_bound_ids(parsed, loop_node.child_by_field_name("left"));
    }
    if loop_node.kind() == "for_statement" {
        let Some(initializer) = loop_node.child_by_field_name("initializer") else {
            return Names::default();
        };
        let mut names = Names::default();
        for declaration in subtree_nodes(initializer) {
            if declaration.kind() == "variable_declarator" {
                names.extend(collect_bound_ids(parsed, declaration.child_by_field_name("name")));
            }
        }
        return names;
    }
    let mut names = collect_bound_ids(parsed, loop_node.child_by_field_name("condition"));
    names.extend(while_body_vars(parsed, loop_node.child_by_field_name("body")));
    names
}

fn is_ref_node(node: Node<'_>) -> bool {
    if node.kind() == "shorthand_property_identifier" {
        return true;
    }
    if node.kind() != "identifier" {
        return false;
    }
    let Some(parent) = node.parent() else {
        return true;
    };
    if parent.kind() == "member_expression" && parent.child_by_field_name("property") == Some(node) {
        return false;
    }
    !(parent.kind() == "pair" && parent.child_by_field_name("key") == Some(node))
}

fn refs_loop_var(parsed: &ParsedFile, node: Node<'_>, targets: &Names<'_>) -> bool {
    let value = parsed.node_text(node);
    if !targets.iter().any(|target| value.contains(target)) {
        return false;
    }
    subtree_nodes(node)
        .into_iter()
        .any(|item| is_ref_node(item) && targets.contains(parsed.node_text(item)))
}

fn prisma_parts(callee: &str) -> Option<(&str, &str)> {
    let parts: Vec<_> = callee.split('.').collect();
    if parts.len() < 3 || !PRISMA_METHODS.contains(&parts[parts.len() - 1]) {
        return None;
    }
    let root = parts[parts.len() - 3].to_lowercase();
    (matches!(root.as_str(), "prisma" | "tx" | "db") || root.ends_with("prisma"))
        .then_some((parts[parts.len() - 2], parts[parts.len() - 1]))
}

fn classify_member_call(callee: &str) -> Option<(&'static str, Severity)> {
    let (receiver, method) = callee.rsplit_once('.')?;
    let base = tail(receiver).to_lowercase();
    if method == "query" && SQL_RECEIVERS.contains(&base.as_str()) {
        return Some(("SQL query", Severity::Error));
    }
    if REDIS_METHODS.contains(&method) && (base == "redis" || base.ends_with("redis") || base.ends_with("redisclient"))
    {
        return Some(("Redis single-key read", Severity::Error));
    }
    None
}

fn classify_awaited_call(parsed: &ParsedFile, call: Node<'_>) -> Option<(&'static str, Severity)> {
    let raw = callee(parsed, call);
    if FETCH_CALLEES.contains(&raw.as_ref()) {
        return Some(("HTTP fetch() waterfall", Severity::Warning));
    }
    if DRIZZLE_PREFIXES.iter().any(|prefix| raw.starts_with(prefix)) {
        return Some(("Drizzle select query", Severity::Error));
    }
    if prisma_parts(&raw).is_some() {
        Some(("Prisma query", Severity::Error))
    } else {
        classify_member_call(&raw)
    }
}

fn loop_findings(parsed: &ParsedFile, loop_node: Node<'_>) -> Vec<Finding> {
    let Some(body) = loop_node.child_by_field_name("body") else {
        return Vec::new();
    };
    let targets = loop_vars(parsed, loop_node);
    if targets.is_empty() {
        return Vec::new();
    }
    let mut findings = Vec::new();
    for node in owned_nodes(body, SCRIPT_STOP) {
        let call = if node.kind() == "await_expression" && node.named_child_count() > 0 {
            node.named_child(0)
        } else {
            None
        };
        let Some(call) = call.filter(|call| call.kind() == "call_expression") else {
            continue;
        };
        let Some((kind, severity)) = classify_awaited_call(parsed, call) else {
            continue;
        };
        if !refs_loop_var(parsed, call, &targets) {
            continue;
        }
        findings.push(finding(
            parsed,
            line_of(call),
            CHECK_ID,
            severity,
            format!("{kind} runs inside a loop over loop item (N+1); batch or parallelize the read"),
        ));
    }
    findings
}

fn is_route_file(parsed: &ParsedFile) -> bool {
    let parts: FxHashSet<String> = parsed
        .pure_path()
        .parent()
        .into_iter()
        .flat_map(|parent| parent.components())
        .filter_map(|component| component.as_os_str().to_str())
        .map(str::to_lowercase)
        .collect();
    if parts.iter().any(|part| ROUTE_PATH_PARTS.contains(&part.as_str())) {
        return true;
    }
    let stem = parsed
        .pure_path()
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("")
        .to_lowercase();
    ROUTE_PATH_PARTS.contains(&stem.as_str()) || stem.ends_with(".route") || stem.ends_with(".controller")
}

fn is_route_ancestor(parsed: &ParsedFile, node: Node<'_>) -> bool {
    if node.kind() == "function_declaration" {
        let name = text(parsed, node.child_by_field_name("name"));
        return HTTP_HANDLER_NAMES.contains(&name)
            && node.parent().is_some_and(|parent| parent.kind() == "export_statement");
    }
    if node.kind() == "call_expression" {
        let raw = callee(parsed, node);
        return raw
            .rsplit_once('.')
            .is_some_and(|(_, method)| ROUTER_METHODS.contains(&method));
    }
    false
}

fn inside_route_handler(parsed: &ParsedFile, node: Node<'_>) -> bool {
    let mut parent = node.parent();
    while let Some(current) = parent {
        if is_route_ancestor(parsed, current) {
            return true;
        }
        parent = current.parent();
    }
    false
}

fn has_take_or_spread(parsed: &ParsedFile, argument: Node<'_>) -> bool {
    if argument.kind() != "object" {
        return true;
    }
    children(argument).into_iter().any(|child| {
        child.kind() == "spread_element"
            || (child.kind() == "pair" && text(parsed, child.child_by_field_name("key")) == "take")
            || (child.kind() == "shorthand_property_identifier" && parsed.node_text(child) == "take")
    })
}

fn unbounded_find_many_findings(parsed: &ParsedFile) -> Vec<Finding> {
    if !parsed.text.contains("findMany") {
        return Vec::new();
    }
    let in_route_file = is_route_file(parsed);
    let mut findings = Vec::new();
    for call in parsed.nodes_of(&["call_expression"]) {
        let raw = callee(parsed, call);
        if prisma_parts(&raw).map(|parts| parts.1) != Some("findMany") {
            continue;
        }
        if !in_route_file && !inside_route_handler(parsed, call) {
            continue;
        }
        let first = call
            .child_by_field_name("arguments")
            .and_then(|arguments| arguments.named_child(0));
        if first.is_none_or(|first| !has_take_or_spread(parsed, first)) {
            findings.push(finding(
                parsed,
                line_of(call),
                CHECK_ID,
                Severity::Warning,
                "unbounded prisma.findMany() without 'take' limit in route handler; add a 'take' cap or pagination",
            ));
        }
    }
    findings
}

pub fn script_loop_findings(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.is_test {
        return Vec::new();
    }
    let mut findings = Vec::new();
    for loop_node in parsed.nodes_of(LOOP_KINDS) {
        findings.extend(loop_findings(parsed, loop_node));
    }
    findings.extend(unbounded_find_many_findings(parsed));
    sorted(findings)
}
