mod gather;
mod task_groups;

use std::collections::BTreeMap;

use tree_sitter::Node;

use self::gather::gather_candidates;
use self::task_groups::task_group_candidates;
use super::collections::unbounded_collection;
use super::limiters::{holds_limiter, limiters_of};
use super::work::is_bounded_work;
use super::{CHECK_ID, FIX, Limiters, PyCtx, durable_workflow};
use crate::checks::boundaries::execution_a::common::{self, Bindings, compact};
use crate::checks::definitions::FileVisitor;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{ParsedFile, line_of, named_children};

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

fn has_list_splat(call: Node<'_>) -> bool {
    call.child_by_field_name("arguments")
        .is_some_and(|args| named_children(args).iter().any(|arg| arg.kind() == "list_splat"))
}

fn is_as_with_item(item: Node<'_>) -> bool {
    item.child_by_field_name("value")
        .is_some_and(|value| value.kind() == "as_pattern")
}

struct PythonFanOutVisitor<'a> {
    has_gather_text: bool,
    has_group_text: bool,
    calls: Vec<Node<'a>>,
    with_items: Vec<Node<'a>>,
}

impl<'a> PythonFanOutVisitor<'a> {
    fn evaluate(self, parsed: &'a ParsedFile, out: &mut Vec<Finding>) {
        let raw_bindings = parsed.import_bindings_ref();
        let Some(has_gather) = async_fan_out_targets(raw_bindings) else {
            return;
        };
        let bindings: Bindings = raw_bindings.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        let ctx = PyCtx {
            parsed,
            bindings,
            imported: parsed.imported_names_ref().iter().cloned().collect(),
        };
        let mut hits = Vec::new();
        if has_gather {
            self.calls
                .into_iter()
                .for_each(|call| gather_candidates(ctx.parsed, &ctx.bindings, call, &mut hits));
        }
        let check_unbounded = |scope| unbounded_collection(&ctx, scope).is_some();
        for item in self.with_items {
            task_group_candidates(ctx.parsed, &ctx.bindings, item, check_unbounded, &mut hits);
        }
        let (mut limiters, mut findings) = (None, BTreeMap::new());
        for (call, loop_node) in hits {
            record_finding(&ctx, call, loop_node, &mut limiters, &mut findings);
        }
        out.extend(findings.into_values());
    }
}

impl<'a> FileVisitor<'a> for PythonFanOutVisitor<'a> {
    fn visit(&mut self, _parsed: &'a ParsedFile, node: Node<'a>) {
        if node.kind() == "call" && self.has_gather_text && has_list_splat(node) {
            self.calls.push(node);
        } else if node.kind() == "with_item" && self.has_group_text && is_as_with_item(node) {
            self.with_items.push(node);
        }
    }

    fn finish(self: Box<Self>, parsed: &'a ParsedFile, out: &mut Vec<Finding>) {
        if !self.calls.is_empty() || !self.with_items.is_empty() {
            (*self).evaluate(parsed, out);
        }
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
    Some(Box::new(PythonFanOutVisitor {
        has_gather_text: parsed.text.contains("gather"),
        has_group_text: parsed.text.contains("TaskGroup") || parsed.text.contains("create_task_group"),
        calls: Vec::new(),
        with_items: Vec::new(),
    }))
}
