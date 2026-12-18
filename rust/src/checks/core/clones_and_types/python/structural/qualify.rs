use tree_sitter::Node;

use super::super::super::python_dump::{
    BLOCK_KIND, CLASS_KIND, COMMENT_KIND, DECORATED_KIND, FUNCTION_KIND, body_block, for_each_named_child,
    has_nested_statement_block, is_docstring_statement, is_protocol_class,
};
use super::super::super::structural::{MINIMUM_FLAT_STATEMENTS, MINIMUM_STATEMENTS};
use super::names::Symbols;

const CASE_CLAUSE: &str = "case_clause";
const CONTROL_FLOW_KINDS: &[&str] = &[
    "if_statement",
    "elif_clause",
    "for_statement",
    "while_statement",
    "try_statement",
    "match_statement",
    "conditional_expression",
];
const NESTED_CLAUSE_KINDS: &[&str] = &[
    "elif_clause",
    "else_clause",
    "except_clause",
    "finally_clause",
    CASE_CLAUSE,
];

pub fn qualifies_complexity(statements: &[Node<'_>]) -> bool {
    if statements.len() >= MINIMUM_FLAT_STATEMENTS {
        return true;
    }
    if statements.len() < MINIMUM_STATEMENTS
        && statements
            .iter()
            .all(|statement| !has_nested_statement_block(*statement))
    {
        return false;
    }
    let mut count = 0usize;
    let mut branch = false;
    let mut pending: Vec<Node<'_>> = statements.to_vec();
    while let Some(node) = pending.pop() {
        count += 1;
        branch |= CONTROL_FLOW_KINDS.contains(&node.kind());
        if (branch && count >= MINIMUM_STATEMENTS) || count >= MINIMUM_FLAT_STATEMENTS {
            return true;
        }
        if matches!(node.kind(), FUNCTION_KIND | CLASS_KIND | DECORATED_KIND) {
            continue;
        }
        push_nested(node, &mut pending);
    }
    count >= MINIMUM_STATEMENTS && has_conditional_expression(statements)
}

fn push_nested<'a>(node: Node<'a>, pending: &mut Vec<Node<'a>>) {
    for_each_named_child(node, |child| match child.kind() {
        BLOCK_KIND => push_block_children(child, pending),
        kind if NESTED_CLAUSE_KINDS.contains(&kind) => push_nested(child, pending),
        _ => {}
    });
}

fn push_block_children<'a>(block: Node<'a>, pending: &mut Vec<Node<'a>>) {
    for_each_named_child(block, |statement| match statement.kind() {
        COMMENT_KIND => {}
        CASE_CLAUSE => push_nested(statement, pending),
        _ => pending.push(statement),
    });
}

fn has_conditional_expression(statements: &[Node<'_>]) -> bool {
    let mut pending: Vec<Node<'_>> = statements.to_vec();
    while let Some(node) = pending.pop() {
        if node.kind() == "conditional_expression" {
            return true;
        }
        if matches!(node.kind(), FUNCTION_KIND | CLASS_KIND | DECORATED_KIND) {
            continue;
        }
        for_each_named_child(node, |child| pending.push(child));
    }
    false
}

pub fn collect_statements<'a>(text: &str, definition: Node<'a>, statements: &mut Vec<Node<'a>>, symbols: Symbols) {
    let Some(block) = body_block(definition) else {
        return;
    };
    let mut first = true;
    for_each_named_child(block, |child| {
        if child.kind_id() == symbols.comment {
            return;
        }
        if std::mem::take(&mut first) && is_docstring_statement(text, child) {
            return;
        }
        statements.push(child);
    });
}

pub fn walkable(text: &str, definition: Node<'_>) -> bool {
    let mut current = definition.parent();
    while let Some(node) = current {
        match node.kind() {
            FUNCTION_KIND => return false,
            CLASS_KIND if is_protocol_class(text, node) => return false,
            _ => {}
        }
        current = node.parent();
    }
    true
}
