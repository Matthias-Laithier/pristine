use std::collections::BTreeMap;

use rustc_hash::FxHashSet;
use tree_sitter::Node;

use super::super::common::{self, Bindings, compact};
use super::collections::unbounded_collection;
use super::limiters::{holds_limiter, limiters_of};
use super::work::is_bounded_work;
use super::{CHECK_ID, FIX, PyCtx, durable_workflow};
use super::{Limiters, loop_clauses};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::calls::calls_of;
use crate::syntax::parsing::subtree_nodes;
use crate::syntax::python_scopes::ancestors;
use crate::syntax::{COMPREHENSION_KINDS, NESTED_SCOPE_KINDS, ParsedFile, line_of, named_children};

const TASK_GROUPS: &[&str] = &["asyncio.TaskGroup", "anyio.create_task_group"];
const SPAWN_METHODS: &[&str] = &["create_task", "start_soon"];

fn is_fan_out(ctx: &PyCtx<'_>, spread: Node<'_>) -> bool {
    if spread.kind() == "call" {
        return compact(ctx.parsed, spread.child_by_field_name("function")) == "map";
    }
    if !COMPREHENSION_KINDS.contains(&spread.kind()) {
        return false;
    }
    let Some(element) = named_children(spread)
        .first()
        .copied()
        .filter(|element| element.kind() == "call")
    else {
        return false;
    };
    let callee = compact(ctx.parsed, element.child_by_field_name("function"));
    let head = callee.split('.').next().unwrap_or("");
    !loop_clauses(spread)
        .into_iter()
        .filter_map(|clause| clause.child_by_field_name("left"))
        .flat_map(subtree_nodes)
        .filter(|node| node.kind() == "identifier")
        .map(|node| ctx.parsed.node_text(node).to_string())
        .collect::<FxHashSet<String>>()
        .contains(head)
}

fn gather_call_loops<'a>(ctx: &PyCtx<'a>, gather: Node<'a>, arguments: Vec<Node<'a>>) -> Vec<(Node<'a>, Node<'a>)> {
    arguments
        .into_iter()
        .filter(|argument| argument.kind() == "list_splat")
        .filter_map(|argument| named_children(argument).first().copied())
        .filter(|spread| is_fan_out(ctx, *spread))
        .map(|spread| (gather, spread))
        .collect()
}

pub fn gathered_loops<'a>(ctx: &PyCtx<'a>) -> Vec<(Node<'a>, Node<'a>)> {
    calls_of(ctx.parsed, "call")
        .into_iter()
        .filter(|(_, callee, _)| common::qualified(callee, &ctx.bindings).as_deref() == Some("asyncio.gather"))
        .flat_map(|(gather, _, arguments)| gather_call_loops(ctx, gather, arguments))
        .collect()
}

fn task_group_alias(parsed: &ParsedFile, item: Node<'_>, bindings: &Bindings) -> Option<String> {
    let value = item
        .child_by_field_name("value")
        .filter(|value| value.kind() == "as_pattern")?;
    let callee = compact(
        parsed,
        named_children(value)
            .first()
            .copied()
            .and_then(|node| node.child_by_field_name("function")),
    );
    let is_group =
        common::qualified(&callee, bindings).is_some_and(|qualified| TASK_GROUPS.contains(&qualified.as_str()));
    if !is_group {
        return None;
    }
    let alias = value.child_by_field_name("alias")?;
    Some(parsed.node_text(alias).to_string())
}

fn spawning_loop<'a>(ctx: &PyCtx<'_>, call: Node<'a>, boundary: Node<'a>) -> Option<Node<'a>> {
    for scope in ancestors(call) {
        if scope.id() == boundary.id() || NESTED_SCOPE_KINDS.contains(&scope.kind()) {
            return None;
        }
        if (scope.kind() == "for_statement" || COMPREHENSION_KINDS.contains(&scope.kind()))
            && unbounded_collection(ctx, scope).is_some()
        {
            return Some(scope);
        }
    }
    None
}

fn spawns_in_task_group<'a>(ctx: &PyCtx<'_>, statement: Node<'a>, alias: &str) -> Vec<(Node<'a>, Node<'a>)> {
    let spawners: FxHashSet<String> = SPAWN_METHODS.iter().map(|method| format!("{alias}.{method}")).collect();
    crate::syntax::calls::calls_in(&ctx.parsed.text, statement, "call")
        .into_iter()
        .filter(|(_, callee, _)| spawners.contains(callee.as_ref()))
        .filter_map(|(spawn, _, _)| spawning_loop(ctx, spawn, statement).map(|loop_node| (spawn, loop_node)))
        .collect()
}

pub fn task_group_loops<'a>(ctx: &PyCtx<'a>) -> Vec<(Node<'a>, Node<'a>)> {
    ctx.parsed
        .nodes_of(&["with_item"])
        .into_iter()
        .filter_map(|item| {
            let alias = task_group_alias(ctx.parsed, item, &ctx.bindings)?;
            let statement = item.parent().and_then(|parent| parent.parent())?;
            Some((statement, alias))
        })
        .flat_map(|(statement, alias)| spawns_in_task_group(ctx, statement, &alias))
        .collect()
}

fn is_bounded(ctx: &PyCtx<'_>, call: Node<'_>, loop_node: Node<'_>, limiters: &Limiters) -> bool {
    let body = (loop_node.kind() == "for_statement")
        .then(|| loop_node.child_by_field_name("body"))
        .flatten();
    let element = if loop_node.kind() == "call" {
        loop_node
            .child_by_field_name("arguments")
            .and_then(|arguments| named_children(arguments).first().copied())
    } else if call.id() != loop_node.id() && loop_node.kind() != "for_statement" {
        named_children(loop_node).first().copied()
    } else {
        Some(call)
    };
    body.is_some_and(|body| holds_limiter(ctx.parsed, body, limiters))
        || element.is_some_and(|element| is_bounded_work(ctx.parsed, element, limiters))
}

fn record_finding(
    ctx: &PyCtx<'_>,
    call: Node<'_>,
    loop_node: Node<'_>,
    limiters: &mut Option<Limiters>,
    findings: &mut BTreeMap<usize, Finding>,
) {
    let Some(collection) = unbounded_collection(ctx, loop_node) else {
        return;
    };
    let limiters = limiters.get_or_insert_with(|| limiters_of(ctx.parsed, &ctx.bindings));
    if is_bounded(ctx, call, loop_node, limiters) {
        return;
    }
    let line = line_of(call);
    findings.entry(line).or_insert_with(|| {
        common::check_finding!(
            ctx.parsed,
            line,
            Severity::Warning,
            format!(
                "'{}' fans out over '{}' with no concurrency bound; {FIX}",
                compact(ctx.parsed, call.child_by_field_name("function")),
                ctx.parsed.node_text(collection)
            ),
        )
    });
}

pub fn python_fan_out(parsed: &ParsedFile) -> Vec<Finding> {
    let bindings = common::python_bindings(parsed);
    if bindings.values().any(|module| durable_workflow(module)) {
        return Vec::new();
    }
    let ctx = PyCtx {
        parsed,
        bindings,
        imported: crate::syntax::python_calls::imported_names(parsed)
            .into_iter()
            .collect(),
    };
    let has_gather = ctx
        .bindings
        .values()
        .any(|target| target == "asyncio" || target == "asyncio.gather");
    let mut candidates = if has_gather { gathered_loops(&ctx) } else { Vec::new() };
    candidates.extend(task_group_loops(&ctx));
    if candidates.is_empty() {
        return Vec::new();
    }
    let mut limiters = None;
    let mut findings = BTreeMap::new();
    for (call, loop_node) in candidates {
        record_finding(&ctx, call, loop_node, &mut limiters, &mut findings);
    }
    findings.into_values().collect()
}
