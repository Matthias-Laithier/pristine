use tree_sitter::Node;

use super::{finding, try_exits_on_success};
use crate::checks::boundaries::execution_a::common;
use crate::checks::definitions::FileVisitor;
use crate::reports::findings::Finding;
use crate::syntax::parsing::owned_nodes;
use crate::syntax::{FUNCTION_KINDS, ParsedFile, named_children};

pub(super) const SCRIPT_LOOPS: &[&str] = &["for_statement", "for_in_statement", "while_statement", "do_statement"];
const SCRIPT_CLASS_KINDS: &[&str] = &[
    "generator_function",
    "class_declaration",
    "abstract_class_declaration",
    "class",
];
const SCRIPT_SLEEPS: &[&str] = &["setTimeout", "globalThis.setTimeout", "window.setTimeout"];
const SCRIPT_FIX: &str =
    "use a dedicated retry utility with bounded attempts, backoff, and jitter instead of manual catch/setTimeout loops";

fn is_promise_executor(parsed: &ParsedFile, node: Node<'_>) -> bool {
    matches!(node.kind(), "arrow_function" | "function_expression")
        && node
            .parent()
            .filter(|parent| parent.kind() == "arguments")
            .and_then(|parent| parent.parent())
            .is_some_and(|new_expression| {
                new_expression.kind() == "new_expression"
                    && common::text(parsed, new_expression.child_by_field_name("constructor")) == "Promise"
            })
}

fn has_script_sleep(parsed: &ParsedFile, root: Node<'_>, stops: &[&str]) -> bool {
    let mut pending: Vec<_> = named_children(root).into_iter().rev().collect();
    while let Some(current) = pending.pop() {
        if stops.contains(&current.kind()) && !is_promise_executor(parsed, current) {
            continue;
        }
        if current.kind() == "call_expression" && SCRIPT_SLEEPS.contains(&common::callee(parsed, current).as_ref()) {
            return true;
        }
        pending.extend(named_children(current).into_iter().rev());
    }
    false
}

fn try_is_script_retry(try_node: Node<'_>, loop_has_sleep: bool, parsed: &ParsedFile, stops: &[&str]) -> bool {
    let catches: Vec<Node<'_>> = named_children(try_node)
        .into_iter()
        .filter(|child| child.kind() == "catch_clause")
        .collect();
    if catches.is_empty() {
        return false;
    }
    catches
        .into_iter()
        .any(|clause| has_script_sleep(parsed, clause, stops))
        || (loop_has_sleep && try_exits_on_success(try_node, stops))
}

fn is_script_retry_loop(loop_node: Node<'_>, parsed: &ParsedFile, stops: &[&str]) -> bool {
    let mut loop_stops: Vec<&str> = stops.to_vec();
    loop_stops.extend(SCRIPT_LOOPS);
    let tries: Vec<Node<'_>> = owned_nodes(loop_node, &loop_stops)
        .into_iter()
        .filter(|node| node.kind() == "try_statement")
        .collect();
    if tries.is_empty() {
        return false;
    }
    let loop_has_sleep = has_script_sleep(parsed, loop_node, &loop_stops);
    tries
        .into_iter()
        .any(|try_node| try_is_script_retry(try_node, loop_has_sleep, parsed, stops))
}

struct ScriptRetryVisitor {
    stops: Vec<&'static str>,
    findings: Vec<Finding>,
}

impl<'a> FileVisitor<'a> for ScriptRetryVisitor {
    fn visit(&mut self, parsed: &'a ParsedFile, node: Node<'a>) {
        if is_script_retry_loop(node, parsed, &self.stops) {
            self.findings.push(finding::retry(parsed, node, SCRIPT_FIX));
        }
    }

    fn finish(self: Box<Self>, _parsed: &'a ParsedFile, out: &mut Vec<Finding>) {
        out.extend(self.findings);
    }
}

pub(super) fn start_script_visitor<'a>() -> Box<dyn FileVisitor<'a> + 'a> {
    let mut stops: Vec<&'static str> = FUNCTION_KINDS.to_vec();
    stops.extend(SCRIPT_CLASS_KINDS);
    Box::new(ScriptRetryVisitor {
        stops,
        findings: Vec::new(),
    })
}
