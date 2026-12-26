use tree_sitter::Node;

use super::LAZY_OPERATORS;
use super::model::{COMPARISON_KINDS, Mutation, SCOPE_KINDS};
use crate::checks::core::values::{has_operator, is_name, last_named_child, scope_of, unparenthesized};
use crate::syntax::fields::{child_by_field_id, field_ids};
use crate::syntax::parsing::typed_subtree_nodes;
use crate::syntax::{Language, ParsedFile, named_children, node_text};
use rustc_hash::FxHashSet;

const ASSIGNMENT_KINDS: &[&str] = &["assignment", "assignment_expression", "augmented_assignment_expression"];
const BLOCK_KINDS: &[&str] = &["block", "statement_block", "module", "program"];
const EMPTY_KINDS: &[&str] = &["none", "null", "undefined"];
const EQUALITY_OPERATORS: &[&str] = &["is", "==", "==="];
const INEQUALITY_OPERATORS: &[&str] = &["is not", "!=", "!=="];
const NEGATION_KINDS: &[&str] = &["not_operator", "unary_expression"];
const NEGATION_OPERATORS: &[&str] = &["not", "!"];

pub(super) fn lazily_initialized(parsed: &ParsedFile) -> FxHashSet<&str> {
    let text = parsed.text.as_str();
    if parsed.language == Language::Python || (!text.contains("??=") && !text.contains("||=")) {
        return FxHashSet::default();
    }
    let fields = field_ids(parsed.language);
    parsed
        .nodes_of(&["augmented_assignment_expression"])
        .into_iter()
        .filter(|node| {
            child_by_field_id(*node, fields.operator)
                .is_some_and(|operator| LAZY_OPERATORS.contains(&node_text(text, operator)))
        })
        .filter_map(|node| child_by_field_id(node, fields.left))
        .map(|left| node_text(text, left))
        .collect()
}

fn compares_with_empty(text: &str, condition: Node<'_>, name: &str, operators: &[&str]) -> bool {
    if !COMPARISON_KINDS.contains(&condition.kind()) || !has_operator(condition, operators) {
        return false;
    }
    let operands: Vec<Option<Node<'_>>> = named_children(condition)
        .into_iter()
        .map(|child| unparenthesized(Some(child)))
        .collect();
    let empty = operands
        .iter()
        .any(|operand| operand.is_some_and(|node| EMPTY_KINDS.contains(&node.kind())));
    empty && operands.iter().any(|operand| is_name(text, *operand, name))
}

fn tests_emptiness(text: &str, condition: Option<Node<'_>>, name: &str) -> bool {
    let Some(condition) = unparenthesized(condition) else {
        return false;
    };
    if NEGATION_KINDS.contains(&condition.kind()) && has_operator(condition, NEGATION_OPERATORS) {
        return is_name(text, last_named_child(condition), name);
    }
    compares_with_empty(text, condition, name, EQUALITY_OPERATORS)
}

fn guards_child(condition_holder: Node<'_>, child: Node<'_>) -> bool {
    if condition_holder.kind() != "if_statement" {
        return false;
    }
    let consequence = condition_holder.child_by_field_name("consequence");
    let holds_condition = condition_holder.child_by_field_name("condition").is_some();
    holds_condition && consequence.is_some_and(|consequence| consequence.id() == child.id())
}

fn guarding_conditions<'a>(node: Node<'a>) -> Vec<Node<'a>> {
    let mut conditions = Vec::new();
    let mut child = node;
    let mut parent = node.parent();
    while let Some(current) = parent {
        if SCOPE_KINDS.contains(&current.kind()) {
            break;
        }
        if guards_child(current, child) {
            conditions.extend(current.child_by_field_name("condition"));
        }
        child = current;
        parent = current.parent();
    }
    conditions
}

fn exits_when_present<'a>(text: &'a str, node: Node<'a>, scope: Node<'a>, name: &str) -> bool {
    if node.kind() != "if_statement" {
        return false;
    }
    let Some(consequence) = node.child_by_field_name("consequence") else {
        return false;
    };
    let present = unparenthesized(node.child_by_field_name("condition")).is_some_and(|condition| {
        is_name(text, Some(condition), name) || compares_with_empty(text, condition, name, INEQUALITY_OPERATORS)
    });
    present
        && typed_subtree_nodes(consequence, &["return_statement"])
            .into_iter()
            .any(|each| scope_of(each, SCOPE_KINDS).is_some_and(|found| found.id() == scope.id()))
}

fn reassigned_after(text: &str, nodes: &[Node<'_>], name: &str) -> bool {
    nodes.iter().any(|node| {
        typed_subtree_nodes(*node, ASSIGNMENT_KINDS)
            .into_iter()
            .any(|each| is_name(text, each.child_by_field_name("left"), name))
    })
}

fn earlier_statements<'a>(node: Node<'a>) -> Option<Vec<Node<'a>>> {
    let mut statement = node;
    while let Some(parent) = statement.parent() {
        if BLOCK_KINDS.contains(&parent.kind()) {
            break;
        }
        statement = parent;
    }
    let block = statement.parent()?;
    let children = named_children(block);
    let position = children.iter().position(|child| child.id() == statement.id())?;
    Some(children[..position].to_vec())
}

pub(super) fn is_lazy_initialization<'a>(text: &'a str, mutation: &Mutation<'a>, scope: Node<'a>) -> bool {
    let guarded = guarding_conditions(mutation.node);
    if guarded
        .into_iter()
        .any(|condition| tests_emptiness(text, Some(condition), mutation.name))
    {
        return true;
    }
    let Some(earlier) = earlier_statements(mutation.node) else {
        return false;
    };
    let guards: Vec<usize> = earlier
        .iter()
        .enumerate()
        .filter(|(_, node)| exits_when_present(text, **node, scope, mutation.name))
        .map(|(index, _)| index)
        .collect();
    let Some(last) = guards.last() else {
        return false;
    };
    !reassigned_after(text, &earlier[last + 1..], mutation.name)
}
