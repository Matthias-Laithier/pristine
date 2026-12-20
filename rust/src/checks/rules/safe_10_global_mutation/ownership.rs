use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use super::model::{COMPARISON_KINDS, Mutation, SCOPE_KINDS};
use crate::checks::core::values::{has_operator, last_named_child, names_in, scope_of, text_at};
use crate::syntax::python_scopes::own_nodes;
use crate::syntax::{ANONYMOUS_FUNCTION_KINDS, named_children, node_text};

const LOOKUP_METHODS: &[&str] = &["get", "has"];
const MEMBERSHIP_OPERATORS: &[&str] = &["in", "not in"];
const PARAMETER_FIELDS: &[&str] = &["name", "pattern"];
const PARAMETER_HOLDERS: &[&str] = &["typed_parameter", "list_splat_pattern", "dictionary_splat_pattern"];
const REGISTRATION_KINDS: &[&str] = &["identifier"];

fn is_lookup_call(text: &str, call: Node<'_>) -> bool {
    let Some(callee) = call.child_by_field_name("function") else {
        return false;
    };
    let method = callee
        .child_by_field_name("attribute")
        .or_else(|| callee.child_by_field_name("property"));
    text_at(text, method).is_some_and(|method| LOOKUP_METHODS.contains(&method))
}

fn lookup_name<'a>(text: &'a str, node: Node<'_>) -> Option<&'a str> {
    if crate::syntax::CALL_KINDS.contains(&node.kind()) {
        let callee = node
            .child_by_field_name("function")
            .filter(|_| is_lookup_call(text, node))?;
        return text_at(text, callee.child_by_field_name("object"));
    }
    if COMPARISON_KINDS.contains(&node.kind()) && has_operator(node, MEMBERSHIP_OPERATORS) {
        return text_at(text, last_named_child(node));
    }
    None
}

fn bind_parameter<'a>(text: &'a str, child: Node<'a>, names: &mut FxHashSet<&'a str>) {
    for field in PARAMETER_FIELDS {
        let candidate = child
            .child_by_field_name(field)
            .filter(|candidate| candidate.kind() == "identifier");
        if let Some(candidate) = candidate {
            names.insert(node_text(text, candidate));
        }
    }
    if child.kind() == "identifier" {
        names.insert(node_text(text, child));
    }
    let holder = PARAMETER_HOLDERS.contains(&child.kind());
    if holder && let Some(first) = child.named_child(0).filter(|first| first.kind() == "identifier") {
        names.insert(node_text(text, first));
    }
}

pub(super) fn parameter_names<'a>(text: &'a str, scope: Node<'a>) -> FxHashSet<&'a str> {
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
    for child in named_children(holder) {
        bind_parameter(text, child, &mut names);
    }
    names
}

pub(super) fn returned_values<'a>(scope: Node<'a>) -> Vec<Node<'a>> {
    if scope.kind() == "arrow_function"
        && let Some(body) = scope.child_by_field_name("body")
        && body.kind() != "statement_block"
    {
        return vec![body];
    }
    let returns = own_nodes(scope, SCOPE_KINDS, None);
    returns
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
        values
            .iter()
            .any(|value| returns_parameter(text, *value, parameter, kinds))
    })
}

fn returns_parameter(text: &str, value: Node<'_>, parameter: &str, kinds: &[&str]) -> bool {
    if value.kind() == "identifier" {
        return kinds.contains(&"identifier") && node_text(text, value) == parameter;
    }
    kinds.contains(&value.kind()) && names_in(text, value).contains(parameter)
}

pub(super) fn is_registration<'a>(text: &'a str, mutation: &Mutation<'a>) -> bool {
    scope_of(mutation.node, SCOPE_KINDS)
        .is_some_and(|scope| stores_and_returns(text, scope, mutation, REGISTRATION_KINDS))
}

fn scope_lookups<'a>(text: &'a str, scope: Node<'a>) -> Vec<(usize, &'a str)> {
    own_nodes(scope, SCOPE_KINDS, None)
        .into_iter()
        .filter_map(|node| lookup_name(text, node).map(|name| (node.start_byte(), name)))
        .collect()
}

pub(super) fn owned_collections<'a>(text: &'a str, candidates: &[(Mutation<'a>, Vec<Node<'a>>)]) -> FxHashSet<&'a str> {
    let mut owned = FxHashSet::default();
    let mut lookups: FxHashMap<usize, Vec<(usize, &'a str)>> = FxHashMap::default();
    for (mutation, scopes) in candidates {
        if owned.contains(mutation.name) || mutation.action.rebinds() {
            continue;
        }
        let Some(scope) = scopes.first().copied() else {
            continue;
        };
        let start = mutation.node.start_byte();
        let scope_lookups = lookups.entry(scope.id()).or_insert_with(|| scope_lookups(text, scope));
        let memoized = scope_lookups
            .iter()
            .take_while(|(at, _)| *at < start)
            .any(|(_, name)| *name == mutation.name);
        if memoized || stores_and_returns(text, scope, mutation, ANONYMOUS_FUNCTION_KINDS) {
            owned.insert(mutation.name);
        }
    }
    owned
}
