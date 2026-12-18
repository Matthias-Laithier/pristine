use super::super::types::{IfBranchPartition, TryHandlerPartition};
use crate::checks::boundaries::data_flow::scattered_settings::branches::py_handler_block;
use crate::syntax::named_children;
use tree_sitter::Node;

fn if_parts<'tree>(if_stmt: Node<'tree>) -> Option<(Option<Node<'tree>>, Vec<Node<'tree>>, Option<Node<'tree>>)> {
    let else_clause = named_children(if_stmt)
        .into_iter()
        .find(|child| child.kind() == "else_clause")?;
    let cons = if_stmt.child_by_field_name("consequence");
    let elifs: Vec<Node<'tree>> = named_children(if_stmt)
        .into_iter()
        .filter(|child| child.kind() == "elif_clause")
        .collect();
    Some((cons, elifs, else_clause.child_by_field_name("body")))
}

fn elif_bodies<'tree>(elifs: &[Node<'tree>]) -> Vec<Option<Node<'tree>>> {
    elifs
        .iter()
        .map(|clause| clause.child_by_field_name("consequence"))
        .collect()
}

fn with_prior<'tree>(
    if_stmt: Node<'tree>,
    cons: Option<Node<'tree>>,
    bodies: Vec<Option<Node<'tree>>>,
    skip_start: Option<usize>,
) -> IfBranchPartition<'tree> {
    (if_stmt, [vec![cons], bodies].concat(), Vec::new(), skip_start)
}

fn with_prior_and_rest<'tree>(
    if_stmt: Node<'tree>,
    cons: Option<Node<'tree>>,
    bodies: Vec<Option<Node<'tree>>>,
    rest: Vec<Option<Node<'tree>>>,
    skip_start: Option<usize>,
) -> IfBranchPartition<'tree> {
    (if_stmt, [vec![cons], bodies].concat(), rest, skip_start)
}

fn elif_partition<'tree>(
    if_stmt: Node<'tree>,
    ancestor: Node<'tree>,
    cons: Option<Node<'tree>>,
    bodies: &[Option<Node<'tree>>],
    elifs: &[Node<'tree>],
    else_body: Option<Node<'tree>>,
) -> Option<IfBranchPartition<'tree>> {
    let index = elifs.iter().position(|clause| *clause == ancestor)?;
    let tail = [bodies[index + 1..].to_vec(), vec![else_body]].concat();
    Some(with_prior_and_rest(
        if_stmt,
        cons,
        bodies[..index].to_vec(),
        tail,
        Some(ancestor.end_byte()),
    ))
}

pub(crate) fn py_if_branch_partition<'tree>(
    ancestor: Node<'tree>,
    branch: Node<'tree>,
) -> Option<IfBranchPartition<'tree>> {
    let if_stmt = if ancestor.kind() == "if_statement" {
        ancestor
    } else {
        ancestor.parent()?
    };
    if if_stmt.kind() != "if_statement" {
        return None;
    }
    let (cons, elifs, else_body) = if_parts(if_stmt)?;
    let bodies = elif_bodies(&elifs);
    let rest = [bodies.clone(), vec![else_body]].concat();
    if ancestor.kind() == "else_clause" {
        return Some(with_prior(if_stmt, cons, bodies, None));
    }
    if ancestor.kind() == "if_statement" {
        return Some((if_stmt, Vec::new(), rest, Some(branch.end_byte())));
    }
    elif_partition(if_stmt, ancestor, cons, &bodies, &elifs, else_body)
}

pub(crate) fn py_try_handler_partition<'tree>(
    try_stmt: Node<'tree>,
    ancestor: Node<'tree>,
    handlers: &[Node<'tree>],
) -> Option<TryHandlerPartition<'tree>> {
    let index = handlers.iter().position(|handler| *handler == ancestor)?;
    let mut prior = vec![try_stmt.child_by_field_name("body")];
    prior.extend(handlers[..index].iter().map(|handler| py_handler_block(*handler)));
    let rest = handlers[index + 1..]
        .iter()
        .map(|handler| py_handler_block(*handler))
        .collect();
    let trailing = handlers[index + 1..]
        .iter()
        .map(|handler| (handler.start_byte(), handler.end_byte()))
        .collect();
    Some((prior, rest, trailing))
}
