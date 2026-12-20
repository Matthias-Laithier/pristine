use std::collections::BTreeMap;

use tree_sitter::Node;

use super::rust_collections::dynamic_collection;
use super::{CHECK_ID, RUST_BOUNDS, SCRIPT_FIX};
use crate::checks::boundaries::execution_a::common;
use crate::checks::definitions::FileVisitor;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::python_scopes::ancestors;
use crate::syntax::{ParsedFile, line_of};

const JOIN_NAMES: &[&str] = &["join_all", "try_join_all"];

fn function_node<'a>(call: Node<'a>) -> Option<Node<'a>> {
    let mut function = call.child_by_field_name("function")?;
    while function.kind() == "generic_function" {
        function = function.child_by_field_name("function")?;
    }
    Some(function)
}

fn may_match_function(parsed: &ParsedFile, function: Node<'_>) -> bool {
    if function.kind() == "field_expression" {
        return parsed.text_of(function.child_by_field_name("field")) == Some("spawn");
    }
    let raw = parsed.node_text(function);
    raw.ends_with("join_all") || raw.ends_with("spawn")
}

fn is_join(callee: &str) -> bool {
    JOIN_NAMES.contains(&callee) || matches!(callee, "futures::future::join_all" | "futures::future::try_join_all")
}

fn scope<'a>(parsed: &'a ParsedFile, node: Node<'a>) -> Node<'a> {
    ancestors(node)
        .into_iter()
        .find(|ancestor| ancestor.kind() == "function_item")
        .unwrap_or_else(|| parsed.root())
}

fn is_spawn(parsed: &ParsedFile, call: Node<'_>, callee: &str) -> bool {
    if matches!(callee, "tokio::spawn" | "tokio::task::spawn") {
        return true;
    }
    if callee == "spawn" && parsed.text.contains("use tokio::spawn") {
        return true;
    }
    let Some(receiver) = callee.strip_suffix(".spawn") else {
        return false;
    };
    let scope = common::compact(parsed, Some(scope(parsed, call)));
    scope
        .split(';')
        .any(|statement| statement.contains("JoinSet::new") && statement.contains(&format!("letmut{receiver}")))
}

fn bounded(parsed: &ParsedFile, node: Node<'_>) -> bool {
    let text = parsed.node_text(scope(parsed, node));
    RUST_BOUNDS.iter().any(|bound| text.contains(bound))
}

fn first_argument(call: Node<'_>) -> Option<Node<'_>> {
    call.child_by_field_name("arguments")
        .filter(|arguments| arguments.named_child_count() > 0)
        .and_then(|arguments| arguments.named_child(0))
}

fn spawned_loop(call: Node<'_>) -> Option<Node<'_>> {
    for ancestor in ancestors(call) {
        if matches!(ancestor.kind(), "function_item" | "closure_expression") {
            return None;
        }
        if matches!(ancestor.kind(), "for_expression" | "while_expression") {
            return Some(ancestor);
        }
    }
    None
}

fn loop_collection(loop_node: Node<'_>) -> Option<Node<'_>> {
    match loop_node.kind() {
        "for_expression" => loop_node.child_by_field_name("value"),
        "while_expression" => loop_node.child_by_field_name("condition"),
        _ => None,
    }
}

fn build_finding(parsed: &ParsedFile, call: Node<'_>, callee: &str, collection: Node<'_>) -> Option<Finding> {
    if bounded(parsed, call)
        || !dynamic_collection(parsed, collection)
        || parsed.rust_semantics().in_test_scope(parsed, call)
    {
        return None;
    }
    let collection = common::compact(parsed, Some(collection));
    Some(common::check_finding!(
        parsed,
        line_of(call),
        Severity::Warning,
        format!("'{callee}' fans out over '{collection}' with no concurrency bound; {SCRIPT_FIX}"),
    ))
}

fn rust_finding(parsed: &ParsedFile, call: Node<'_>) -> Option<Finding> {
    let function = function_node(call)?;
    if !may_match_function(parsed, function) {
        return None;
    }
    let compact_callee = common::compact(parsed, Some(function));
    let callee = compact_callee.trim_start_matches("::");
    if is_join(callee) {
        let collection = first_argument(call)?;
        return build_finding(parsed, call, callee, collection);
    }
    if !is_spawn(parsed, call, callee) {
        return None;
    }
    let loop_node = spawned_loop(call)?;
    let collection = loop_collection(loop_node)?;
    build_finding(parsed, call, callee, collection)
}

#[derive(Default)]
struct RustFanOutVisitor {
    findings: BTreeMap<usize, Finding>,
}

impl<'a> FileVisitor<'a> for RustFanOutVisitor {
    fn visit(&mut self, parsed: &'a ParsedFile, node: Node<'a>) {
        if let Some(finding) = rust_finding(parsed, node) {
            self.findings.entry(finding.line).or_insert(finding);
        }
    }

    fn finish(self: Box<Self>, _parsed: &'a ParsedFile, out: &mut Vec<Finding>) {
        out.extend(self.findings.into_values());
    }
}

pub(super) fn start_rust<'a>() -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    Some(Box::new(RustFanOutVisitor::default()))
}
