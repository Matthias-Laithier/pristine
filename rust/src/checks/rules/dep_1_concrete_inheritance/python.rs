use tree_sitter::Node;

use super::shared::{Candidates, Classes, Counts, MIN_CLASSES, Model, is_stub, report, statements};
use crate::checks::composition::oop_and_imports::class_syntax::{extension_name, methods, module_classes};
use crate::reports::findings::Finding;
use crate::syntax::parsing::subtree_nodes;
use crate::syntax::{ParsedFile, named_children};

const STUB_KINDS: &[&str] = &["pass_statement", "ellipsis", "raise_statement"];
const EMPTY_VALUES: &[&str] = &[
    "none",
    "list",
    "dictionary",
    "tuple",
    "true",
    "false",
    "string",
    "integer",
];

fn bare_bases<'a>(parsed: &'a ParsedFile, node: Node<'a>) -> Vec<&'a str> {
    let Some(holder) = node.child_by_field_name("superclasses") else {
        return Vec::new();
    };
    named_children(holder)
        .into_iter()
        .map(|base| parsed.node_text(base))
        .collect()
}

fn python_concrete(parsed: &ParsedFile, node: Node<'_>, name: &str) -> bool {
    let plain = bare_bases(parsed, node).iter().all(|base| *base == "object");
    if !plain || node.child_by_field_name("type_parameters").is_some() || extension_name(name) {
        return false;
    }
    let decorated = node
        .parent()
        .is_some_and(|parent| parent.kind() == "decorated_definition");
    let abstracted = subtree_nodes(node)
        .iter()
        .any(|child| child.kind() == "decorator" && parsed.node_text(*child).contains("abstractmethod"));
    if decorated || abstracted {
        return false;
    }
    !methods(parsed, node, true)
        .values()
        .any(|method| is_stub(&statements(*method, true), STUB_KINDS, EMPTY_VALUES, true))
}

fn single_base_candidates<'a>(parsed: &'a ParsedFile, classes: &Classes<'a>) -> Candidates<'a> {
    let mut candidates: Candidates<'a> = classes
        .iter()
        .filter_map(|(name, node)| {
            let bases = bare_bases(parsed, *node);
            let [base] = bases[..] else {
                return None;
            };
            classes.contains_key(base).then_some((*name, *node, base))
        })
        .collect();
    candidates.sort_by_key(|(_, node, _)| node.start_byte());
    candidates
}

pub(super) fn python_overrides(parsed: &ParsedFile) -> Vec<Finding> {
    let classes = module_classes(parsed, &["class_definition"]);
    if classes.len() < MIN_CLASSES {
        return Vec::new();
    }
    let mut counts = Counts::default();
    for node in classes.values() {
        for base in bare_bases(parsed, *node) {
            *counts.entry(base).or_insert(0) += 1;
        }
    }
    let candidates = single_base_candidates(parsed, &classes);
    report(
        parsed,
        &classes,
        &candidates,
        &counts,
        &Model {
            concrete: python_concrete,
            python: true,
        },
    )
}
