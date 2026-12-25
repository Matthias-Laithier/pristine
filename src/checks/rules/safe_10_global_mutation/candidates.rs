use rustc_hash::FxHashSet;
use tree_sitter::Node;

use super::model::{Globals, Mutation, SCOPE_KINDS, has_callable_kind};
use super::scopes_of;
use super::writes::{binding_spans_in_scopes, called_mutation, deleted_mutation, written_target};
use crate::syntax::fields::{FieldIds, child_by_field_id, field_ids};
use crate::syntax::{Language, ParsedFile, kind_id_for};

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

fn byte_oriented(parsed: &ParsedFile, globals: &Globals<'_>) -> bool {
    let text = parsed.text.as_str();
    if !parsed.language.is_script() || globals.len() > 6 || text.len() < 1000 {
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
    occurrences <= limit
}

fn is_ident_boundary(bytes: &[u8], start: usize, len: usize) -> bool {
    let is_id = |&b: &u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'$';
    !start.checked_sub(1).and_then(|i| bytes.get(i)).is_some_and(is_id) && !bytes.get(start + len).is_some_and(is_id)
}

fn collect_name_ancestors<'a>(
    parsed: &'a ParsedFile,
    name: &str,
    kind_ids: &[u16],
    seen: &mut FxHashSet<usize>,
    nodes: &mut Vec<Node<'a>>,
) {
    let (text, bytes) = (parsed.text.as_str(), parsed.bytes());
    for (start, _) in text
        .match_indices(name)
        .filter(|(s, _)| is_ident_boundary(bytes, *s, name.len()))
    {
        collect_ancestors(parsed, start, name, kind_ids, seen, nodes);
    }
}

fn nodes_from_names<'a>(parsed: &'a ParsedFile, globals: &Globals<'_>, kind_ids: &[u16]) -> Vec<Node<'a>> {
    let (mut nodes, mut seen) = (Vec::new(), FxHashSet::default());
    for name in globals.keys() {
        collect_name_ancestors(parsed, name, kind_ids, &mut seen, &mut nodes);
    }
    nodes.sort_by_key(|node| (node.start_byte(), std::cmp::Reverse(node.end_byte())));
    nodes
}

fn collect_ancestors<'a>(
    parsed: &'a ParsedFile,
    start: usize,
    name: &str,
    kind_ids: &[u16],
    seen: &mut FxHashSet<usize>,
    nodes: &mut Vec<Node<'a>>,
) {
    let mut current = parsed.root().named_descendant_for_byte_range(start, start + name.len());
    while let Some(node) = current {
        if kind_ids.contains(&node.kind_id()) && seen.insert(node.id()) {
            nodes.push(node);
        }
        current = node.parent();
    }
}

fn dispatch_mutation<'a>(
    node: Node<'a>,
    globals: &Globals<'a>,
    text: &'a str,
    fields: &FieldIds,
    language: Language,
) -> Option<Mutation<'a>> {
    match node.kind() {
        "assignment" | "assignment_expression" | "augmented_assignment" | "augmented_assignment_expression" => {
            written_target(node, child_by_field_id(node, fields.left), globals, text, fields)
        }
        "update_expression" => written_target(node, child_by_field_id(node, fields.argument), globals, text, fields),
        "delete_statement" | "unary_expression" => deleted_mutation(node, globals, text, fields),
        "call" | "call_expression" => called_mutation(node, globals, text, fields, language),
        _ => None,
    }
}

fn raw_mutations<'a>(parsed: &'a ParsedFile, globals: &Globals<'a>) -> Vec<Mutation<'a>> {
    let text = parsed.text.as_str();
    let fields = field_ids(parsed.language);
    let kinds = mutation_kinds(parsed, globals, text);
    let nodes = if byte_oriented(parsed, globals) {
        let ids: Vec<u16> = kinds.iter().map(|kind| kind_id_for(parsed.language, kind)).collect();
        nodes_from_names(parsed, globals, &ids)
    } else {
        parsed.nodes_of(&kinds)
    };
    nodes
        .into_iter()
        .filter_map(|node| dispatch_mutation(node, globals, text, fields, parsed.language))
        .collect()
}

fn maximal_scopes<'a>(scoped: &[(Mutation<'a>, Vec<Node<'a>>)]) -> Vec<Node<'a>> {
    let mut seen_out = Vec::new();
    for outer in scoped.iter().filter_map(|(_, scopes)| scopes.last().copied()) {
        if !contains_node(&seen_out, outer.id()) {
            seen_out.push(outer);
        }
    }
    seen_out
}

fn contains_node(nodes: &[Node<'_>], id: usize) -> bool {
    nodes.iter().any(|item| item.id() == id)
}

fn unshadowed<'a>(
    parsed: &'a ParsedFile,
    scoped: Vec<(Mutation<'a>, Vec<Node<'a>>)>,
) -> Vec<(Mutation<'a>, Vec<Node<'a>>)> {
    let names: FxHashSet<&str> = scoped.iter().map(|(mutation, _)| mutation.name).collect();
    let scopes = maximal_scopes(&scoped);
    let spans = binding_spans_in_scopes(parsed, &scopes, &names);
    let mut candidates: Vec<_> = scoped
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
    unshadowed(parsed, scoped)
}
