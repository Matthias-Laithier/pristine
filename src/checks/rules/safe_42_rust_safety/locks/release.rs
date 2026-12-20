use tree_sitter::Node;

use super::ownership::{
    assignment_node, binding_identifier, container_moved_owner, transfer_assignment_owner, transfer_owner,
};
use crate::syntax::{ParsedFile, named_children};

pub(super) fn owners_at_await<'a>(
    parsed: &'a ParsedFile,
    block: Node<'_>,
    after_byte: usize,
    await_node: Node<'_>,
    binding: &'a str,
) -> Option<Vec<&'a str>> {
    let mut owners = vec![binding];
    for (enclosing_block, before_byte) in block_steps_to_await(block, await_node) {
        if !advance_block_owners(parsed, enclosing_block, after_byte, before_byte, &mut owners) {
            return None;
        }
    }
    Some(owners)
}

fn block_steps_to_await<'tree>(block: Node<'tree>, await_node: Node<'tree>) -> Vec<(Node<'tree>, usize)> {
    let mut steps = Vec::new();
    let mut current = await_node;
    while current.id() != block.id() {
        let Some(parent) = current.parent() else {
            break;
        };
        if parent.kind() == "block" {
            steps.push((parent, current.start_byte()));
        }
        current = parent;
    }
    steps.reverse();
    steps
}

fn advance_block_owners<'a>(
    parsed: &'a ParsedFile,
    enclosing_block: Node<'_>,
    after_byte: usize,
    before_byte: usize,
    owners: &mut Vec<&'a str>,
) -> bool {
    for stmt in named_children(enclosing_block) {
        if stmt.end_byte() <= after_byte {
            continue;
        }
        if stmt.start_byte() >= before_byte {
            break;
        }
        if !advance_statement(parsed, stmt, owners) {
            return false;
        }
    }
    true
}

fn advance_statement<'a>(parsed: &'a ParsedFile, stmt: Node<'_>, owners: &mut Vec<&'a str>) -> bool {
    if stmt.kind() == "let_declaration" {
        return advance_let_declaration(parsed, stmt, owners);
    }
    if let Some(assign) = assignment_node(stmt) {
        return advance_assignment(parsed, assign, owners);
    }
    !stmt_releases(parsed, stmt, owners)
}

fn advance_assignment<'a>(parsed: &'a ParsedFile, assign: Node<'_>, owners: &mut Vec<&'a str>) -> bool {
    let Some(right) = assign.child_by_field_name("right") else {
        return true;
    };
    if let Some(moved) = container_moved_owner(parsed, right, owners) {
        return transfer_assignment_owner(parsed, assign, moved, owners);
    }
    !expr_releases(parsed, right, owners)
}

fn advance_let_declaration<'a>(parsed: &'a ParsedFile, stmt: Node<'_>, owners: &mut Vec<&'a str>) -> bool {
    let Some(value) = stmt.child_by_field_name("value") else {
        return true;
    };
    if let Some(moved) = container_moved_owner(parsed, value, owners) {
        transfer_owner(parsed, stmt, moved, owners);
        return true;
    }
    if expr_releases(parsed, value, owners) {
        return false;
    }
    if let Some(shadowed) = binding_identifier(parsed, stmt) {
        owners.retain(|owner| *owner != shadowed);
    }
    true
}

fn stmt_releases(parsed: &ParsedFile, stmt: Node<'_>, owners: &[&str]) -> bool {
    match stmt.kind() {
        "expression_statement" => stmt
            .named_child(0)
            .is_some_and(|expr| expr_releases(parsed, expr, owners)),
        "let_declaration" => stmt
            .child_by_field_name("value")
            .is_some_and(|value| expr_releases(parsed, value, owners)),
        _ => expr_releases(parsed, stmt, owners),
    }
}

fn expr_releases(parsed: &ParsedFile, expr: Node<'_>, owners: &[&str]) -> bool {
    match expr.kind() {
        "return_expression" | "break_expression" | "continue_expression" => true,
        "try_expression" | "parenthesized_expression" => expr
            .named_child(0)
            .is_some_and(|inner| expr_releases(parsed, inner, owners)),
        "call_expression" => call_releases(parsed, expr, owners),
        "assignment_expression" => expr
            .child_by_field_name("right")
            .is_some_and(|right| expr_releases(parsed, right, owners)),
        "block" => !advance_block_owners(parsed, expr, 0, usize::MAX, &mut owners.to_vec()),
        "if_expression" => if_releases(parsed, expr, owners),
        "match_expression" => match_releases(parsed, expr, owners),
        _ => false,
    }
}

fn arg_releases(parsed: &ParsedFile, arg: Node<'_>, owners: &[&str]) -> bool {
    container_moved_owner(parsed, arg, owners).is_some() || expr_releases(parsed, arg, owners)
}

fn call_releases(parsed: &ParsedFile, call: Node<'_>, owners: &[&str]) -> bool {
    if args_release(parsed, call, owners) {
        return true;
    }
    let Some(function) = call
        .child_by_field_name("function")
        .filter(|node| node.kind() == "field_expression")
    else {
        return false;
    };
    let Some(receiver) = function.child_by_field_name("value") else {
        return false;
    };
    let field = function.child_by_field_name("field").map(|node| parsed.node_text(node));
    if matches!(field, Some("into_inner" | "into"))
        && receiver.kind() == "identifier"
        && owners.contains(&parsed.node_text(receiver))
    {
        return true;
    }
    receiver.kind() == "call_expression" && call_releases(parsed, receiver, owners)
}

fn args_release(parsed: &ParsedFile, call: Node<'_>, owners: &[&str]) -> bool {
    let Some(arguments) = call.child_by_field_name("arguments") else {
        return false;
    };
    named_children(arguments)
        .into_iter()
        .any(|arg| arg_releases(parsed, arg, owners))
}

fn if_releases(parsed: &ParsedFile, expr: Node<'_>, owners: &[&str]) -> bool {
    let Some(consequence) = expr.child_by_field_name("consequence") else {
        return false;
    };
    let Some(else_body) = expr
        .child_by_field_name("alternative")
        .and_then(|alternative| alternative.named_child(0))
    else {
        return false;
    };
    expr_releases(parsed, consequence, owners) && expr_releases(parsed, else_body, owners)
}

fn match_releases(parsed: &ParsedFile, expr: Node<'_>, owners: &[&str]) -> bool {
    if expr
        .child_by_field_name("value")
        .is_some_and(|value| value.kind() == "identifier" && owners.contains(&parsed.node_text(value)))
    {
        return true;
    }
    let Some(body) = expr.child_by_field_name("body") else {
        return false;
    };
    let arms: Vec<Node<'_>> = named_children(body)
        .into_iter()
        .filter(|child| child.kind() == "match_arm")
        .collect();
    !arms.is_empty()
        && arms.into_iter().all(|arm| {
            arm.child_by_field_name("value")
                .is_some_and(|value| expr_releases(parsed, value, owners))
        })
}
