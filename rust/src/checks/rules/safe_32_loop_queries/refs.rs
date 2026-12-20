use std::rc::Rc;

use crate::syntax::COMPREHENSION_KINDS;
use crate::syntax::parsing::subtree_nodes;

use crate::checks::boundaries::backend::common::{Names, Node, PY_SCOPE_BREAK, ParsedFile, children, is_attr_name};

pub fn is_var_ref(node: Node<'_>) -> bool {
    if node.kind() != "identifier" || is_attr_name(node) {
        return false;
    }
    let parent = node.parent();
    parent.is_none_or(|parent| parent.kind() != "keyword_argument" || parent.child_by_field_name("name") != Some(node))
}

pub fn target_names<'a>(parsed: &'a ParsedFile, node: Option<Node<'_>>) -> Names<'a> {
    let Some(node) = node else {
        return Names::default();
    };
    let identifiers = subtree_nodes(node).into_iter();
    let bound = identifiers.filter(|node| node.kind() == "identifier" && !is_attr_name(*node));
    bound
        .map(|node| parsed.node_text(node))
        .filter(|name| *name != "_")
        .collect()
}

pub fn expr_refs_targets<'a>(parsed: &'a ParsedFile, root: Node<'a>, targets: &Names<'a>) -> bool {
    let root_text = parsed.node_text(root);
    if !targets.iter().any(|target| root_text.contains(target)) {
        return false;
    }
    let mut pending = vec![(root, Rc::new(targets.clone()))];
    while let Some((node, active)) = pending.pop() {
        if PY_SCOPE_BREAK.contains(&node.kind()) {
            continue;
        }
        if COMPREHENSION_KINDS.contains(&node.kind()) {
            push_comprehension(parsed, node, &active, &mut pending);
            continue;
        }
        if is_var_ref(node) && active.contains(parsed.node_text(node)) {
            return true;
        }
        for child in children(node) {
            pending.push((child, Rc::clone(&active)));
        }
    }
    false
}

fn push_comprehension<'a, 'tree>(
    parsed: &ParsedFile,
    comprehension: Node<'tree>,
    active: &Rc<Names<'a>>,
    pending: &mut Vec<(Node<'tree>, Rc<Names<'a>>)>,
) {
    let nodes = children(comprehension);
    let first = nodes.iter().find(|child| child.kind() == "for_in_clause").copied();
    let inner = Rc::new(inner_names(parsed, &nodes, active));
    for child in nodes {
        let iterable = (Some(child) == first)
            .then(|| child.child_by_field_name("right"))
            .flatten();
        if let Some(right) = iterable {
            pending.push((right, Rc::clone(active)));
        } else if Some(child) != first && !inner.is_empty() {
            pending.push((child, Rc::clone(&inner)));
        }
    }
}

fn inner_names<'a>(parsed: &ParsedFile, nodes: &[Node<'_>], active: &Names<'a>) -> Names<'a> {
    let mut inner = active.clone();
    let clauses = nodes.iter().filter(|child| child.kind() == "for_in_clause");
    let bound = clauses.flat_map(|clause| target_names(parsed, clause.child_by_field_name("left")));
    for name in bound {
        inner.remove(name);
    }
    inner
}
