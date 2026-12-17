//! Ownership rules that exempt memoized collections, registries, and lazy
//! initialization from SAFE-10.
//!
//! A collection a function reads before writing it is a memo the function
//! owns; a registry filled by a function that stores a parameter and hands it
//! back is reported instead.

use rustc_hash::FxHashSet;
use tree_sitter::Node;

use super::writes::{Mutation, SCOPE_KINDS, scope_of};
use crate::checks::core::values::support::last_named_child;
use crate::syntax::parsing::subtree_nodes;
use crate::syntax::python_scopes::own_nodes;
use crate::syntax::{CALL_KINDS, node_text};

pub const COMPARISON_KINDS: &[&str] = &["comparison_operator", "binary_expression"];
pub const LOOKUP_METHODS: &[&str] = &["get", "has"];
pub const MEMBERSHIP_OPERATORS: &[&str] = &["in", "not in"];
pub const PARAMETER_FIELDS: &[&str] = &["name", "pattern"];
pub const PARAMETER_HOLDERS: &[&str] = &["typed_parameter", "list_splat_pattern", "dictionary_splat_pattern"];
pub const REGISTRATION_KINDS: &[&str] = &["identifier"];
pub const NEGATION_KINDS: &[&str] = &["not_operator", "unary_expression"];
pub const NEGATION_OPERATORS: &[&str] = &["not", "!"];
pub const EQUALITY_OPERATORS: &[&str] = &["is", "==", "==="];
pub const INEQUALITY_OPERATORS: &[&str] = &["is not", "!=", "!=="];
pub const BLOCK_KINDS: &[&str] = &["block", "statement_block", "module", "program"];
pub const EMPTY_KINDS: &[&str] = &["none", "null", "undefined"];
pub const ASSIGNMENT_KINDS: &[&str] = &["assignment", "assignment_expression", "augmented_assignment_expression"];
pub const ANONYMOUS_FUNCTION_KINDS: &[&str] = &["lambda", "arrow_function", "function_expression"];

fn names_in<'a>(text: &'a str, node: Node<'_>) -> FxHashSet<&'a str> {
    subtree_nodes(node)
        .into_iter()
        .filter(|each| each.kind() == "identifier")
        .map(|each| node_text(text, each))
        .collect()
}

fn unparenthesized<'a>(mut node: Option<Node<'a>>) -> Option<Node<'a>> {
    while let Some(current) = node {
        if current.kind() != "parenthesized_expression" || current.named_child_count() == 0 {
            return Some(current);
        }
        node = current.named_child(0);
    }
    None
}

fn is_name(text: &str, node: Option<Node<'_>>, name: &str) -> bool {
    unparenthesized(node).is_some_and(|node| node.kind() == "identifier" && node_text(text, node) == name)
}

fn has_operator(node: Node<'_>, operators: &[&str]) -> bool {
    let mut cursor = node.walk();
    node.children(&mut cursor)
        .any(|child| !child.is_named() && operators.contains(&child.kind()))
}

fn text_at<'a>(text: &'a str, node: Option<Node<'_>>) -> Option<&'a str> {
    node.map(|node| node_text(text, node))
}

fn is_lookup(text: &str, node: Node<'_>, name: &str) -> bool {
    if CALL_KINDS.contains(&node.kind()) {
        let Some(callee) = node.child_by_field_name("function") else {
            return false;
        };
        let method = callee
            .child_by_field_name("attribute")
            .or_else(|| callee.child_by_field_name("property"));
        return text_at(text, callee.child_by_field_name("object")) == Some(name)
            && text_at(text, method).is_some_and(|method| LOOKUP_METHODS.contains(&method));
    }
    if COMPARISON_KINDS.contains(&node.kind()) {
        return has_operator(node, MEMBERSHIP_OPERATORS) && text_at(text, last_named_child(node)) == Some(name);
    }
    false
}

fn parameter_names<'a>(text: &'a str, scope: Node<'a>) -> FxHashSet<&'a str> {
    let holder = scope
        .child_by_field_name("parameters")
        .or_else(|| scope.child_by_field_name("parameter"));
    let Some(holder) = holder else {
        return FxHashSet::default();
    };
    if holder.kind() == "identifier" {
        return [node_text(text, holder)].into_iter().collect();
    }
    let mut names = FxHashSet::default();
    for child in crate::syntax::named_children(holder) {
        for field in PARAMETER_FIELDS {
            if let Some(candidate) = child.child_by_field_name(field)
                && candidate.kind() == "identifier"
            {
                names.insert(node_text(text, candidate));
            }
        }
        if child.kind() == "identifier" {
            names.insert(node_text(text, child));
        }
        if PARAMETER_HOLDERS.contains(&child.kind())
            && let Some(first) = child.named_child(0)
            && first.kind() == "identifier"
        {
            names.insert(node_text(text, first));
        }
    }
    names
}

fn returned_values<'a>(scope: Node<'a>) -> Vec<Node<'a>> {
    if scope.kind() == "arrow_function"
        && let Some(body) = scope.child_by_field_name("body")
        && body.kind() != "statement_block"
    {
        return vec![body];
    }
    own_nodes(scope, SCOPE_KINDS, None)
        .into_iter()
        .filter(|node| node.kind() == "return_statement" && node.named_child_count() > 0)
        .filter_map(|node| node.named_child(0))
        .collect()
}

fn stores_and_returns<'a>(text: &'a str, scope: Node<'a>, mutation: &Mutation<'a>, kinds: &[&str]) -> bool {
    let parameters = parameter_names(text, scope);
    if parameters.is_empty() {
        return false;
    }
    let stored: Vec<&str> = names_in(text, mutation.node)
        .intersection(&parameters)
        .copied()
        .collect();
    if stored.is_empty() {
        return false;
    }
    let values = returned_values(scope);
    stored.iter().any(|parameter| {
        values.iter().any(|value| {
            if value.kind() == "identifier" {
                kinds.contains(&"identifier") && node_text(text, *value) == *parameter
            } else {
                kinds.contains(&value.kind()) && names_in(text, *value).contains(parameter)
            }
        })
    })
}

pub fn is_registration<'a>(text: &'a str, mutation: &Mutation<'a>) -> bool {
    scope_of(mutation.node).is_some_and(|scope| stores_and_returns(text, scope, mutation, REGISTRATION_KINDS))
}

/// Names of collection bindings the writing function owns: read before the
/// write (a memo), or returned after storing a parameter (a factory).
pub fn owned_collections<'a>(text: &'a str, mutations: &[Mutation<'a>]) -> FxHashSet<&'a str> {
    let mut owned = FxHashSet::default();
    for mutation in mutations {
        if owned.contains(mutation.name) || mutation.action.rebinds() {
            continue;
        }
        let Some(scope) = scope_of(mutation.node) else {
            continue;
        };
        let start = mutation.node.start_byte();
        let memoized = own_nodes(scope, SCOPE_KINDS, None)
            .into_iter()
            .take_while(|node| node.start_byte() < start)
            .any(|node| is_lookup(text, node, mutation.name));
        if memoized || stores_and_returns(text, scope, mutation, ANONYMOUS_FUNCTION_KINDS) {
            owned.insert(mutation.name);
        }
    }
    owned
}

fn compares_with_empty(text: &str, condition: Node<'_>, name: &str, operators: &[&str]) -> bool {
    if !COMPARISON_KINDS.contains(&condition.kind()) || !has_operator(condition, operators) {
        return false;
    }
    let operands: Vec<Option<Node<'_>>> = crate::syntax::named_children(condition)
        .into_iter()
        .map(|child| unparenthesized(Some(child)))
        .collect();
    operands
        .iter()
        .any(|operand| operand.is_some_and(|node| EMPTY_KINDS.contains(&node.kind())))
        && operands.iter().any(|operand| is_name(text, *operand, name))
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

fn guarding_conditions<'a>(node: Node<'a>) -> Vec<Node<'a>> {
    let mut conditions = Vec::new();
    let mut child = node;
    let mut parent = node.parent();
    while let Some(current) = parent {
        if SCOPE_KINDS.contains(&current.kind()) {
            break;
        }
        if current.kind() == "if_statement"
            && let (Some(condition), Some(consequence)) = (
                current.child_by_field_name("condition"),
                current.child_by_field_name("consequence"),
            )
            && consequence.id() == child.id()
        {
            conditions.push(condition);
        }
        child = current;
        parent = current.parent();
    }
    conditions
}

fn exits_when_present<'a>(text: &'a str, node: Node<'a>, scope: Node<'a>, name: &str) -> bool {
    let Some(consequence) = node.child_by_field_name("consequence") else {
        return false;
    };
    if node.kind() != "if_statement" {
        return false;
    }
    let cond = unparenthesized(node.child_by_field_name("condition"));
    let present = cond.is_some_and(|cond| {
        is_name(text, Some(cond), name) || compares_with_empty(text, cond, name, INEQUALITY_OPERATORS)
    });
    present
        && subtree_nodes(consequence).into_iter().any(|each| {
            each.kind() == "return_statement" && scope_of(each).is_some_and(|found| found.id() == scope.id())
        })
}

/// A write guarded by an emptiness test, or one that only follows an early
/// return when the value is already present.
pub fn is_lazy_initialization<'a>(text: &'a str, mutation: &Mutation<'a>) -> bool {
    if guarding_conditions(mutation.node)
        .into_iter()
        .any(|condition| tests_emptiness(text, Some(condition), mutation.name))
    {
        return true;
    }
    let Some(scope) = scope_of(mutation.node) else {
        return false;
    };
    let mut statement = mutation.node;
    while let Some(parent) = statement.parent() {
        if BLOCK_KINDS.contains(&parent.kind()) {
            break;
        }
        statement = parent;
    }
    let Some(block) = statement.parent() else {
        return false;
    };
    let children = crate::syntax::named_children(block);
    let Some(position) = children.iter().position(|child| child.id() == statement.id()) else {
        return false;
    };
    let earlier = &children[..position];
    let guards: Vec<usize> = earlier
        .iter()
        .enumerate()
        .filter(|(_, node)| exits_when_present(text, **node, scope, mutation.name))
        .map(|(index, _)| index)
        .collect();
    let Some(last) = guards.last() else {
        return false;
    };
    !earlier[last + 1..].iter().any(|node| {
        subtree_nodes(*node).into_iter().any(|each| {
            ASSIGNMENT_KINDS.contains(&each.kind()) && is_name(text, each.child_by_field_name("left"), mutation.name)
        })
    })
}
