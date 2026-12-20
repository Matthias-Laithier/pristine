use tree_sitter::Node;

use super::common::warning;
use crate::reports::findings::Finding;
use crate::syntax::parsing::{line_of, owned_nodes};
use crate::syntax::{ParsedFile, named_children};

const CHECK_ID: &str = "SAFE-40";
const EXCEPT_BOUNDARIES: &[&str] = &[
    "function_definition",
    "lambda",
    "class_definition",
    "except_clause",
    "except_group_clause",
];
const TRY_CLAUSE_KINDS: &[&str] = &["except_clause", "except_group_clause", "else_clause", "finally_clause"];
const UNCHAINED_MSG: &str =
    "raises a new exception inside except without chaining; use 'raise ... from err' (or 'from None')";
const REDUNDANT_TRY_MSG: &str = "redundant try/except that only re-raises; remove the try wrapper";

fn clause_block(clause: Node<'_>) -> Option<Node<'_>> {
    let last_index = u32::try_from(clause.named_child_count().checked_sub(1)?).ok()?;
    clause.named_child(last_index).filter(|block| block.kind() == "block")
}

fn new_uncaught(node: Node<'_>) -> bool {
    let bare = (0..node.child_count()).all(|index| node.child(index).is_none_or(|child| child.kind() != "from"));
    node.kind() == "raise_statement"
        && node.named_child_count() > 0
        && bare
        && node.named_child(0).is_some_and(|raised| raised.kind() == "call")
}

fn unchained_raises(parsed: &ParsedFile, clause: Node<'_>) -> Vec<Finding> {
    let Some(block) = clause_block(clause) else {
        return Vec::new();
    };
    owned_nodes(block, EXCEPT_BOUNDARIES)
        .into_iter()
        .filter(|node| new_uncaught(*node))
        .map(|node| warning(parsed, CHECK_ID, line_of(node), UNCHAINED_MSG))
        .collect()
}

fn redundant_try_finding(parsed: &ParsedFile, try_statement: Node<'_>) -> Option<Finding> {
    let mut clauses = named_children(try_statement)
        .into_iter()
        .filter(|child| TRY_CLAUSE_KINDS.contains(&child.kind()));
    let clause = clauses.next()?;
    if clauses.next().is_some() || clause.kind() != "except_clause" {
        return None;
    }
    let statements: Vec<_> = named_children(clause_block(clause)?)
        .into_iter()
        .filter(|child| child.kind() != "comment")
        .collect();
    let bare_raise =
        statements.len() == 1 && statements[0].kind() == "raise_statement" && statements[0].named_child_count() == 0;
    bare_raise.then(|| warning(parsed, CHECK_ID, line_of(try_statement), REDUNDANT_TRY_MSG))
}

pub(super) fn exception_findings(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.is_test || !parsed.text.contains("raise") {
        return Vec::new();
    }
    let mut findings = Vec::new();
    if parsed.text.contains("except") {
        findings.extend(
            parsed
                .nodes_of(&["except_clause"])
                .into_iter()
                .flat_map(|clause| unchained_raises(parsed, clause)),
        );
    }
    if parsed.text.contains("try") {
        findings.extend(
            parsed
                .nodes_of(&["try_statement"])
                .into_iter()
                .filter_map(|statement| redundant_try_finding(parsed, statement)),
        );
    }
    findings
}
