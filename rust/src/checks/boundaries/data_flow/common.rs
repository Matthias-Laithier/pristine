#[path = "syntax/nodes.rs"]
mod nodes;
#[path = "syntax/strings.rs"]
mod strings;
#[path = "text_helpers.rs"]
mod text;

pub use crate::syntax::parsing::compact_str as compact;
pub use nodes::{
    PY_COMMENT, SCRIPT_COMMENT_KINDS, assignment_statement, dotted_name, first_named_child, first_non_comment_child,
    has_test_attribute, has_unnamed_operator, in_rust_test_scope, non_comment_children, py_first_non_comment,
    py_non_comment_children, spread_children, unwrap_nodes, unwrap_parens,
};
pub use strings::{mentions, node_text_or, py_string_literal, regex_matches, script_string_literal, split_tail};
pub use text::{matching_outer_parens, split_top_level, strip_outer_pairs};

use tree_sitter::Node;

use crate::reports::findings::{Finding, Severity};
use crate::syntax::{ParsedFile, line_of, named_children};

pub fn finding_at(
    parsed: &ParsedFile,
    node: Node<'_>,
    check_id: &'static str,
    severity: Severity,
    message: impl Into<String>,
) -> Finding {
    Finding::code(&parsed.path, line_of(node), check_id, severity, message)
}

pub fn push_line(findings: &mut Vec<Finding>, reported: &mut Vec<usize>, finding: Finding) {
    if reported.contains(&finding.line) {
        return;
    }
    reported.push(finding.line);
    findings.push(finding);
}

pub fn extend_findings<'tree>(
    nodes: impl IntoIterator<Item = Node<'tree>>,
    findings: &mut Vec<Finding>,
    finding: impl FnMut(Node<'tree>) -> Option<Finding>,
) {
    findings.extend(nodes.into_iter().filter_map(finding));
}

pub fn class_findings<'tree>(
    definition: Node<'tree>,
    findings: &mut Vec<Finding>,
    finding: impl FnMut(Node<'tree>) -> Option<Finding>,
) {
    let Some(body) = definition.child_by_field_name("body") else {
        return;
    };
    extend_findings(named_children(body), findings, finding);
}

pub fn method_fix<'a>(table: &[(&'a str, &'a str)], name: &str) -> Option<&'a str> {
    table.iter().find_map(|(method, fix)| (*method == name).then_some(*fix))
}

#[cfg(test)]
pub mod test_support;
