use tree_sitter::Node;

use crate::reports::findings::{Finding, Severity};
use crate::syntax::ParsedFile;

use super::super::contract::{children, finding};
use super::{placeholder_return, throw_stub_text};

const SCRIPT_FN_KINDS: &[&str] = &[
    "function_declaration",
    "method_definition",
    "arrow_function",
    "function_expression",
];
const SCRIPT_THROW_MSG: &str =
    "unimplemented production stub throws '{}'; implement the behavior instead of shipping a placeholder";

fn sole_script_throw<'a>(function: Node<'a>) -> Option<Node<'a>> {
    let body = function
        .child_by_field_name("body")
        .filter(|body| body.kind() == "statement_block")?;
    let mut statements = children(body).into_iter().filter(|child| child.kind() != "comment");
    let first = statements.next()?;
    (statements.next().is_none() && first.kind() == "throw_statement").then_some(first)
}

fn throw_finding(parsed: &ParsedFile, function: Node<'_>) -> Option<Finding> {
    let throw = sole_script_throw(function)?;
    let text = parsed.node_text(throw);
    if !text.contains("Error") || !throw_stub_text(text) {
        return None;
    }
    let shortened: String = text.chars().take(60).collect();
    Some(finding(
        parsed,
        throw,
        "STR-24",
        Severity::Error,
        SCRIPT_THROW_MSG.replace("{}", &shortened),
    ))
}

fn is_declaration_file(path: &str) -> bool {
    [".d.ts", ".d.mts", ".d.cts"]
        .iter()
        .any(|suffix| path.ends_with(suffix))
}

pub(super) fn script_stubs(parsed: &ParsedFile) -> Vec<Finding> {
    if is_declaration_file(&parsed.path) {
        return Vec::new();
    }
    let mut findings: Vec<_> = parsed
        .nodes_of(SCRIPT_FN_KINDS)
        .into_iter()
        .filter_map(|function| throw_finding(parsed, function))
        .collect();
    findings.extend(
        parsed
            .nodes_of(&["return_statement"])
            .into_iter()
            .filter_map(|ret| placeholder_return(parsed, ret, &["string", "template_string"])),
    );
    findings
}
