use tree_sitter::Node;

use super::shared::{Candidates, Classes, Counts, MIN_CLASSES, Model, is_stub, report, statements};
use crate::checks::composition::oop_and_imports::class_syntax::{
    ALL_SCRIPT_CLASSES, base_name, body_children, extension_name, methods, module_classes, plain_header,
};
use crate::reports::findings::Finding;
use crate::syntax::ParsedFile;
use crate::syntax::parsing::subtree_nodes;

const SCRIPT_CLASS_KINDS: &[&str] = &["class_declaration", "abstract_class_declaration"];
const CONSTANT_KINDS: &[&str] = &["null", "true", "false", "number", "string", "array", "object"];
const ABSTRACT_MEMBERS: &[&str] = &["abstract_method_signature", "method_signature", "decorator"];

fn script_concrete(parsed: &ParsedFile, node: Node<'_>, name: &str) -> bool {
    if !plain_header(node) || extension_name(name) {
        return false;
    }
    let decorated = subtree_nodes(node).iter().any(|child| child.kind() == "decorator");
    let abstracted = body_children(node)
        .iter()
        .any(|member| ABSTRACT_MEMBERS.contains(&member.kind()));
    if decorated || abstracted {
        return false;
    }
    !methods(parsed, node, false)
        .values()
        .any(|method| is_stub(&statements(*method, false), &["throw_statement"], CONSTANT_KINDS, false))
}

fn base_candidates<'a>(parsed: &'a ParsedFile, classes: &Classes<'a>) -> Candidates<'a> {
    let mut candidates: Candidates<'a> = classes
        .iter()
        .filter_map(|(name, node)| {
            let base = base_name(parsed, *node)?;
            classes.contains_key(base).then_some((*name, *node, base))
        })
        .collect();
    candidates.sort_by_key(|(_, node, _)| node.start_byte());
    candidates
}

pub(super) fn script_overrides(parsed: &ParsedFile) -> Vec<Finding> {
    let classes = module_classes(parsed, SCRIPT_CLASS_KINDS);
    if classes.len() < MIN_CLASSES {
        return Vec::new();
    }
    let candidates = base_candidates(parsed, &classes);
    if candidates.is_empty() {
        return Vec::new();
    }
    let mut counts = Counts::default();
    for node in parsed.nodes_of(ALL_SCRIPT_CLASSES) {
        if let Some(base) = base_name(parsed, node) {
            *counts.entry(base).or_insert(0) += 1;
        }
    }
    report(
        parsed,
        &classes,
        &candidates,
        &counts,
        &Model {
            concrete: script_concrete,
            python: false,
        },
    )
}
