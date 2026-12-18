use rustc_hash::FxHashSet;
use tree_sitter::Node;

use super::model::{Globals, Mutation, SCOPE_KINDS, has_callable_kind};
use super::writes::{binding_spans_for, called_mutation, deleted_mutation, written_target};
use super::{LAZY_OPERATORS, scopes_of};
use crate::syntax::{Language, ParsedFile, node_text};

pub(super) fn lazily_initialized(parsed: &ParsedFile) -> FxHashSet<&str> {
    let text = parsed.text.as_str();
    if parsed.language == Language::Python || (!text.contains("??=") && !text.contains("||=")) {
        return FxHashSet::default();
    }
    let assignments = parsed.nodes_of(&["augmented_assignment_expression"]);
    assignments
        .into_iter()
        .filter(|node| {
            node.child_by_field_name("operator")
                .is_some_and(|operator| LAZY_OPERATORS.contains(&node_text(text, operator)))
        })
        .filter_map(|node| node.child_by_field_name("left"))
        .map(|left| node_text(text, left))
        .collect()
}

fn is_shadowed(scopes: &[Node<'_>], spans: &[Node<'_>]) -> bool {
    scopes.iter().any(|scope| {
        spans
            .iter()
            .any(|binding| scope.start_byte() <= binding.start_byte() && binding.end_byte() <= scope.end_byte())
    })
}

fn mutation_kinds(parsed: &ParsedFile, globals: &Globals<'_>, text: &str) -> Vec<&'static str> {
    let python = parsed.language == Language::Python;
    let mut kinds = Vec::with_capacity(5);
    if python {
        kinds.extend(["assignment", "augmented_assignment", "delete_statement"]);
    } else {
        kinds.extend([
            "assignment_expression",
            "augmented_assignment_expression",
            "update_expression",
        ]);
        if text.contains("delete") {
            kinds.push("unary_expression");
        }
    }
    if globals.values().any(|kinds| has_callable_kind(*kinds)) {
        kinds.push(if python { "call" } else { "call_expression" });
    }
    kinds
}

fn byte_oriented(parsed: &ParsedFile, globals: &Globals<'_>, kinds: &[&str]) -> bool {
    let text = parsed.text.as_str();
    if !parsed.language.is_script() || globals.len() > 6 || parsed.total_named < 500 {
        return false;
    }
    let limit = 6 * globals.len() + 2;
    let mut occurrences = 0;
    for name in globals.keys() {
        occurrences += text.matches(name).take(limit + 1).count();
        if occurrences > limit {
            return false;
        }
    }
    occurrences <= limit && occurrences * globals.len() * 100 <= parsed.total_named * kinds.len()
}

fn nodes_from_names<'a>(parsed: &'a ParsedFile, globals: &Globals<'_>, kinds: &[&str]) -> Vec<Node<'a>> {
    let text = parsed.text.as_str();
    let mut nodes = Vec::new();
    let mut seen = FxHashSet::default();
    for name in globals.keys() {
        for (start, _) in text.match_indices(name) {
            collect_ancestors(parsed, start, name, kinds, &mut seen, &mut nodes);
        }
    }
    nodes.sort_by_key(|node| (node.start_byte(), std::cmp::Reverse(node.end_byte())));
    nodes
}

fn collect_ancestors<'a>(
    parsed: &'a ParsedFile,
    start: usize,
    name: &str,
    kinds: &[&str],
    seen: &mut FxHashSet<usize>,
    nodes: &mut Vec<Node<'a>>,
) {
    let mut current = parsed.root().named_descendant_for_byte_range(start, start + name.len());
    while let Some(node) = current {
        if kinds.contains(&node.kind()) && seen.insert(node.id()) {
            nodes.push(node);
        }
        current = node.parent();
    }
}

fn raw_mutations<'a>(parsed: &'a ParsedFile, globals: &Globals<'a>) -> Vec<Mutation<'a>> {
    let text = parsed.text.as_str();
    let kinds = mutation_kinds(parsed, globals, text);
    let nodes = if byte_oriented(parsed, globals, &kinds) {
        nodes_from_names(parsed, globals, &kinds)
    } else {
        kinds.iter().flat_map(|kind| parsed.nodes_of(&[*kind])).collect()
    };
    nodes
        .into_iter()
        .filter_map(|node| match node.kind() {
            "assignment" | "assignment_expression" | "augmented_assignment" | "augmented_assignment_expression" => {
                written_target(node, node.child_by_field_name("left"), globals, text)
            }
            "update_expression" => written_target(node, node.child_by_field_name("argument"), globals, text),
            "delete_statement" | "unary_expression" => deleted_mutation(node, globals, text),
            "call" | "call_expression" => called_mutation(node, globals, text),
            _ => None,
        })
        .collect()
}

pub(super) fn collect_candidates<'a>(
    parsed: &'a ParsedFile,
    globals: &Globals<'a>,
) -> Vec<(Mutation<'a>, Vec<Node<'a>>)> {
    let scoped: Vec<_> = raw_mutations(parsed, globals)
        .into_iter()
        .map(|mutation| {
            let scopes = scopes_of(mutation.node, SCOPE_KINDS);
            (mutation, scopes)
        })
        .filter(|(_, scopes)| !scopes.is_empty())
        .collect();
    if scoped.is_empty() {
        return Vec::new();
    }
    let names: FxHashSet<&str> = scoped.iter().map(|(mutation, _)| mutation.name).collect();
    let spans = binding_spans_for(parsed, &names);
    let mut candidates: Vec<(Mutation<'_>, Vec<Node<'_>>)> = scoped
        .into_iter()
        .filter(|(mutation, scopes)| match spans.get(mutation.name) {
            None => true,
            Some(name_spans) => !is_shadowed(scopes, name_spans),
        })
        .collect();
    if candidates.len() > 1 {
        candidates
            .sort_by_key(|(mutation, _)| (mutation.node.start_byte(), std::cmp::Reverse(mutation.node.end_byte())));
    }
    candidates
}
