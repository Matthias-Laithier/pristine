mod task_groups;

use std::collections::BTreeMap;

use rustc_hash::FxHashSet;
use tree_sitter::Node;

use self::task_groups::task_group_candidates;
use super::PyCtx;
use super::collections::unbounded_collection;
use super::limiters::{holds_limiter, limiters_of};
use super::work::is_bounded_work;
use super::{CHECK_ID, FIX, durable_workflow};
use super::{Limiters, loop_clauses};
use crate::checks::boundaries::execution_a::common::{self, Bindings, compact};
use crate::checks::definitions::FileVisitor;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::calls::callee_of;
use crate::syntax::parsing::subtree_nodes;
use crate::syntax::{COMPREHENSION_KINDS, ParsedFile, line_of, named_children};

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

fn gather_candidates<'a>(ctx: &PyCtx<'a>, call: Node<'a>, out: &mut Vec<(Node<'a>, Node<'a>)>) {
    let callee = callee_of(&ctx.parsed.text, call);
    if common::qualified(&callee, &ctx.bindings).as_deref() == Some("asyncio.gather") {
        let args = call
            .child_by_field_name("arguments")
            .map(named_children)
            .unwrap_or_default();
        out.extend(gather_call_loops(ctx, call, args));
    }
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

struct PythonFanOutVisitor<'a> {
    ctx: PyCtx<'a>,
    has_gather: bool,
    gather_hits: Vec<(Node<'a>, Node<'a>)>,
    group_hits: Vec<(Node<'a>, Node<'a>)>,
}

impl<'a> FileVisitor<'a> for PythonFanOutVisitor<'a> {
    fn visit(&mut self, _parsed: &'a ParsedFile, node: Node<'a>) {
        if node.kind() == "call" && self.has_gather {
            gather_candidates(&self.ctx, node, &mut self.gather_hits);
        } else if node.kind() == "with_item" {
            task_group_candidates(
                self.ctx.parsed,
                &self.ctx.bindings,
                node,
                |scope| unbounded_collection(&self.ctx, scope).is_some(),
                &mut self.group_hits,
            );
        }
    }

    fn finish(self: Box<Self>, _parsed: &'a ParsedFile, out: &mut Vec<Finding>) {
        let mut limiters = None;
        let mut findings = BTreeMap::new();
        for (call, loop_node) in self.gather_hits.into_iter().chain(self.group_hits) {
            record_finding(&self.ctx, call, loop_node, &mut limiters, &mut findings);
        }
        out.extend(findings.into_values());
    }
}

fn async_fan_out_targets(raw_bindings: &std::collections::HashMap<String, String>) -> Option<bool> {
    if raw_bindings.values().any(|module| durable_workflow(module)) {
        return None;
    }
    let has_gather = raw_bindings
        .values()
        .any(|target| target == "asyncio" || target == "asyncio.gather");
    let has_group = raw_bindings.values().any(|target| {
        matches!(
            target.as_str(),
            "asyncio" | "asyncio.TaskGroup" | "anyio" | "anyio.create_task_group"
        )
    });
    (has_gather || has_group).then_some(has_gather)
}

pub(super) fn start_python<'a>(parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    if !parsed.text.contains("asyncio") && !parsed.text.contains("anyio") {
        return None;
    }
    let raw_bindings = parsed.import_bindings_ref();
    let has_gather = async_fan_out_targets(raw_bindings)?;
    let bindings: Bindings = raw_bindings.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    let ctx = PyCtx {
        parsed,
        bindings,
        imported: parsed.imported_names_ref().iter().cloned().collect(),
    };
    Some(Box::new(PythonFanOutVisitor {
        ctx,
        has_gather,
        gather_hits: Vec::new(),
        group_hits: Vec::new(),
    }))
}
