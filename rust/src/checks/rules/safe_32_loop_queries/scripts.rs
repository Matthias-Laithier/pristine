use crate::syntax::parsing::{owned_nodes, subtree_nodes};

use super::script_calls::{classify_awaited_call, unbounded_find_many_findings};
use crate::checks::boundaries::backend::common::{
    Finding, LOOPS_CHECK_ID, Names, Node, ParsedFile, Severity, children, error, line_of, sorted, warning,
};

static LOOP_KINDS: &[&str] = &["for_statement", "for_in_statement", "while_statement"];
static SCRIPT_STOP: &[&str] = &[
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

pub fn script_loop_findings(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.is_test {
        return Vec::new();
    }
    let bytes = parsed.bytes();
    let may_loop = memchr::memmem::find(bytes, b"await").is_some()
        && (memchr::memmem::find(bytes, b"for").is_some() || memchr::memmem::find(bytes, b"while").is_some());
    let mut findings = Vec::new();
    if may_loop {
        for loop_node in parsed.nodes_of(LOOP_KINDS) {
            findings.extend(loop_findings(parsed, loop_node));
        }
    }
    findings.extend(unbounded_find_many_findings(parsed));
    sorted(findings)
}

fn loop_findings(parsed: &ParsedFile, loop_node: Node<'_>) -> Vec<Finding> {
    let Some(body) = loop_node.child_by_field_name("body") else {
        return Vec::new();
    };
    let targets = loop_vars(parsed, loop_node);
    let calls = owned_nodes(body, SCRIPT_STOP).into_iter().filter_map(awaited_call);
    let refs = calls.filter(|call| refs_loop_var(parsed, *call, &targets));
    refs.filter_map(|call| {
        let (kind, severity) = classify_awaited_call(parsed, call)?;
        Some(loop_finding(parsed, call, kind, severity))
    })
    .collect()
}

fn loop_finding(parsed: &ParsedFile, call: Node<'_>, kind: &str, severity: Severity) -> Finding {
    let message = format!("{kind} runs inside a loop over loop item (N+1); batch or parallelize the read");
    let line = line_of(call);
    if severity == Severity::Error {
        return error(parsed, line, LOOPS_CHECK_ID, message);
    }
    warning(parsed, line, LOOPS_CHECK_ID, message)
}

fn awaited_call(node: Node<'_>) -> Option<Node<'_>> {
    if node.kind() != "await_expression" || node.named_child_count() == 0 {
        return None;
    }
    node.named_child(0).filter(|call| call.kind() == "call_expression")
}

fn is_bound_id(item: Node<'_>) -> bool {
    if !matches!(item.kind(), "identifier" | "shorthand_property_identifier_pattern") {
        return false;
    }
    let parent = item.parent();
    parent.is_none_or(|parent| parent.kind() != "pair_pattern" || parent.child_by_field_name("key") != Some(item))
}

fn collect_bound_ids<'a>(parsed: &'a ParsedFile, node: Option<Node<'_>>) -> Names<'a> {
    let Some(node) = node else {
        return Names::default();
    };
    let items = subtree_nodes(node).into_iter().filter(|item| is_bound_id(*item));
    items
        .map(|item| parsed.node_text(item))
        .filter(|name| *name != "_")
        .collect()
}

fn loop_vars<'a>(parsed: &'a ParsedFile, loop_node: Node<'_>) -> Names<'a> {
    if loop_node.kind() == "for_in_statement" {
        return collect_bound_ids(parsed, loop_node.child_by_field_name("left"));
    }
    if loop_node.kind() == "for_statement" {
        let initializer = loop_node.child_by_field_name("initializer");
        return subtree_nodes_of(parsed, initializer);
    }
    let mut names = collect_bound_ids(parsed, loop_node.child_by_field_name("condition"));
    names.extend(declared_in(parsed, loop_node.child_by_field_name("body")));
    names
}

fn subtree_nodes_of<'a>(parsed: &'a ParsedFile, node: Option<Node<'_>>) -> Names<'a> {
    let declarations = node.map(subtree_nodes).unwrap_or_default().into_iter();
    declarations
        .filter(|declaration| declaration.kind() == "variable_declarator")
        .flat_map(|declaration| collect_bound_ids(parsed, declaration.child_by_field_name("name")))
        .collect()
}

fn declared_in<'a>(parsed: &'a ParsedFile, body: Option<Node<'_>>) -> Names<'a> {
    let statements = body.map(children).unwrap_or_default();
    let declarations = statements.into_iter();
    declarations
        .filter(|statement| matches!(statement.kind(), "lexical_declaration" | "variable_declaration"))
        .flat_map(children)
        .filter(|declaration| declaration.kind() == "variable_declarator")
        .flat_map(|declaration| collect_bound_ids(parsed, declaration.child_by_field_name("name")))
        .collect()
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
