use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use crate::clients::injection::matching::{RECEIVER, dotted_path};
use crate::clients::syntax::{
    CLASS_KIND, ancestors, enclosing_functions, is_method, node_text, own_nodes, receiver_name,
};
use crate::syntax::ParsedFile;

use super::{CLASS_STOP, NESTED_SCOPES};

pub fn owning_class(node: Node<'_>) -> Option<Node<'_>> {
    ancestors(node)
        .into_iter()
        .find(|ancestor| ancestor.kind() == CLASS_KIND)
}

pub fn receiver_attribute(parsed: &ParsedFile, target: Option<Node<'_>>, function: Node<'_>) -> Option<String> {
    let target = target.filter(|target| target.kind() == "attribute")?;
    let receiver = target.child_by_field_name("object")?;
    let is_receiver = node_text(parsed, receiver) == receiver_name(parsed, function).unwrap_or_default();
    is_receiver
        .then(|| target.child_by_field_name("attribute"))
        .flatten()
        .map(|attribute| node_text(parsed, attribute).to_string())
}

pub fn receiver_stores<'t>(parsed: &'t ParsedFile, function: Node<'t>) -> Vec<(Node<'t>, String, Option<Node<'t>>)> {
    let Some(owner) = owning_class(function).filter(|_| is_method(function)) else {
        return Vec::new();
    };
    own_nodes(parsed, function, NESTED_SCOPES.as_slice())
        .into_iter()
        .filter(|assignment| assignment.kind() == "assignment")
        .filter_map(|assignment| {
            let left = assignment.child_by_field_name("left");
            let attribute = receiver_attribute(parsed, left, function)?;
            Some((owner, attribute, assignment.child_by_field_name("right")))
        })
        .collect()
}

pub fn attribute_target<'t>(parsed: &ParsedFile, assignment: Node<'t>) -> Option<(Node<'t>, String)> {
    let left = assignment.child_by_field_name("left");
    if let Some(function) = enclosing_functions(assignment).into_iter().next() {
        let attribute = receiver_attribute(parsed, left, function)?;
        let owner = owning_class(function).filter(|_| is_method(function))?;
        return Some((owner, attribute));
    }
    let mut block = assignment.parent()?;
    if block.kind() == "expression_statement" {
        block = block.parent()?;
    }
    let owner = if block.kind() == "block" { block.parent() } else { None };
    let is_field =
        owner.is_some_and(|owner| owner.kind() == CLASS_KIND) && left.is_some_and(|left| left.kind() == "identifier");
    if !is_field {
        return None;
    }
    Some((owner?, left.map(|left| node_text(parsed, left).to_string())?))
}

fn memoized_receiver(
    parsed: &ParsedFile,
    function: Option<Node<'_>>,
    cache: &mut FxHashMap<usize, Option<String>>,
) -> Option<String> {
    let function = function?;
    if let Some(cached) = cache.get(&function.id()) {
        return cached.clone();
    }
    let receiver = receiver_name(parsed, function);
    cache.insert(function.id(), receiver.clone());
    receiver
}

pub fn callee_paths(parsed: &ParsedFile, scope: Node<'_>) -> FxHashSet<Vec<String>> {
    let mut paths = FxHashSet::default();
    let mut receivers: FxHashMap<usize, Option<String>> = FxHashMap::default();
    for node in own_nodes(parsed, scope, CLASS_STOP) {
        if node.kind() != "call" {
            continue;
        }
        let Some(mut path) = dotted_path(parsed, node.child_by_field_name("function")) else {
            continue;
        };
        let function = enclosing_functions(node).into_iter().next();
        if path.first().map(String::as_str) == memoized_receiver(parsed, function, &mut receivers).as_deref() {
            path[0] = RECEIVER.to_string();
        }
        paths.insert(path);
    }
    paths
}
