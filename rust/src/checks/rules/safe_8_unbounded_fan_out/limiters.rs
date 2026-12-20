use rustc_hash::FxHashSet;
use tree_sitter::Node;

use super::{ACQUIRING_METHODS, LIMITER_FACTORIES, Limiters};
use crate::checks::boundaries::execution_a::common::{self, Bindings, node_tail};
use crate::syntax::calls::callee_of;
use crate::syntax::parsing::{is_async, subtree_nodes};
use crate::syntax::python_scopes::{
    ASSIGNMENT_KIND, CLASS_KIND, FUNCTION_KIND, ancestors, enclosing_functions, module_root,
};
use crate::syntax::{ParsedFile, named_children};

fn limiter_target<'a>(
    parsed: &ParsedFile,
    assignment: Node<'a>,
    bindings: &Bindings,
) -> Option<(Node<'a>, Option<Node<'a>>)> {
    let target = assignment.child_by_field_name("left")?;
    let value = assignment
        .child_by_field_name("right")
        .filter(|value| value.kind() == "call")?;
    let callee = callee_of(&parsed.text, value);
    if !common::qualified(&callee, bindings).is_some_and(|qualified| LIMITER_FACTORIES.contains(&qualified.as_str())) {
        return None;
    }
    let holder = ancestors(assignment)
        .into_iter()
        .find(|ancestor| matches!(ancestor.kind(), FUNCTION_KIND | CLASS_KIND));
    Some((target, holder))
}

fn is_attribute_target(target: Node<'_>, holder: Option<Node<'_>>) -> bool {
    target.kind() == "attribute"
        || (target.kind() == "identifier" && holder.is_some_and(|holder| holder.kind() == CLASS_KIND))
}

fn scope_id(root: Node<'_>, scope: Option<Node<'_>>) -> usize {
    scope.map_or_else(|| root.id(), |scope| scope.id())
}

pub fn limiters_of(parsed: &ParsedFile, bindings: &Bindings) -> Limiters {
    let root = parsed.root();
    let mut limiters = Limiters {
        named: FxHashSet::default(),
        attributes: FxHashSet::default(),
        bindings: bindings.clone(),
    };
    for assignment in crate::syntax::parsing::typed_subtree_nodes(root, &[ASSIGNMENT_KIND]) {
        let Some((target, holder)) = limiter_target(parsed, assignment, bindings) else {
            continue;
        };
        if is_attribute_target(target, holder) {
            limiters.attributes.insert(node_tail(parsed, target));
        } else {
            let scope = enclosing_functions(assignment).into_iter().next();
            limiters
                .named
                .insert((scope_id(root, scope), parsed.node_text(target).to_string()));
        }
    }
    limiters
}

pub(super) fn is_limiter(parsed: &ParsedFile, reference: Node<'_>, limiters: &Limiters) -> bool {
    if reference.kind() == "attribute" {
        return limiters.attributes.contains(&node_tail(parsed, reference));
    }
    if reference.kind() != "identifier" {
        return false;
    }
    let text = parsed.node_text(reference);
    enclosing_functions(reference)
        .into_iter()
        .chain(std::iter::once(module_root(reference)))
        .any(|scope| limiters.named.contains(&(scope.id(), text.to_string())))
}

fn entered_value(item: Node<'_>) -> Option<Node<'_>> {
    let value = item.child_by_field_name("value")?;
    named_children(value)
        .first()
        .copied()
        .filter(|_| value.kind() == "as_pattern")
        .or(Some(value))
}

fn entered_values(statement: Node<'_>) -> Vec<Node<'_>> {
    subtree_nodes(statement)
        .into_iter()
        .filter(|item| item.kind() == "with_item")
        .filter_map(entered_value)
        .collect()
}

fn acquired_value<'a>(parsed: &ParsedFile, node: Node<'a>) -> Option<Node<'a>> {
    let awaited = named_children(node).first().copied().filter(|_| node.kind() == "await");
    let function = awaited
        .filter(|awaited| awaited.kind() == "call")
        .and_then(|awaited| awaited.child_by_field_name("function"))?;
    if function.kind() != "attribute" || !ACQUIRING_METHODS.contains(&node_tail(parsed, function).as_str()) {
        return None;
    }
    function.child_by_field_name("object")
}

pub(super) fn held_references<'a>(parsed: &ParsedFile, body: Node<'a>) -> Vec<Node<'a>> {
    let mut references = Vec::new();
    for node in subtree_nodes(body) {
        if node.kind() == "with_statement" && is_async(node) {
            references.extend(entered_values(node));
        } else if let Some(reference) = acquired_value(parsed, node) {
            references.push(reference);
        }
    }
    references
}

pub fn holds_limiter(parsed: &ParsedFile, body: Node<'_>, limiters: &Limiters) -> bool {
    held_references(parsed, body)
        .into_iter()
        .any(|reference| is_limiter(parsed, reference, limiters))
}
