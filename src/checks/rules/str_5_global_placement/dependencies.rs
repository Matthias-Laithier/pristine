use tree_sitter::Node;

use crate::checks::core::placement::cohesion::shared::Set;
use crate::syntax::ParsedFile;
use crate::syntax::fields::field_ids;

use super::attr_meta::collect_identifiers_into;
use super::bindings::{Declaration, ModuleState};

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$'
}

fn source_has_any_ident(source: &str, names: &Set) -> bool {
    if !source.is_ascii() {
        return true;
    }
    let bytes = source.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if !is_ident_byte(bytes[i]) {
            i += 1;
            continue;
        }
        let start = i;
        while i < bytes.len() && is_ident_byte(bytes[i]) {
            i += 1;
        }
        if let Some(token) = source.get(start..i)
            && names.contains(token)
        {
            return true;
        }
    }
    false
}

fn dependency_suffix(state: &ModuleState<'_>, dependencies: &Set) -> Vec<usize> {
    let Some(start) = dependencies
        .iter()
        .filter_map(|name| state.last_declarations.get(name))
        .min()
    else {
        return Vec::new();
    };
    (*start..state.declarations.len()).collect()
}

fn all_covered(related: &Set, declarations: &[Declaration<'_>], suffix: &[usize]) -> bool {
    suffix
        .iter()
        .all(|index| !related.is_disjoint(&declarations[*index].names))
}

fn may_match_frontier(declaration: &Declaration<'_>, frontier: &Set) -> bool {
    if !frontier.is_disjoint(&declaration.names) {
        return true;
    }
    if let Some(refs) = declaration.peek_references() {
        return !frontier.is_disjoint(refs);
    }
    declaration
        .source_text
        .is_none_or(|source| source_has_any_ident(source, frontier))
}

fn grow_declaration(
    declaration: &Declaration<'_>,
    frontier: &Set,
    work: &mut Set,
    next_frontier: &mut Set,
    known_names: &Set,
    parsed: &ParsedFile,
) -> bool {
    if !may_match_frontier(declaration, frontier) {
        return false;
    }
    let name_matched = !frontier.is_disjoint(&declaration.names);
    let references = declaration.references(parsed);
    if !name_matched && frontier.is_disjoint(references) {
        return false;
    }
    for name in &declaration.names {
        if work.insert(name.clone()) {
            next_frontier.insert(name.clone());
        }
    }
    for name in references.intersection(known_names) {
        if work.insert(name.clone()) {
            next_frontier.insert(name.clone());
        }
    }
    true
}

fn grow_pass(
    pending: Vec<usize>,
    declarations: &[Declaration<'_>],
    frontier: &Set,
    work: &mut Set,
    known_names: &Set,
    parsed: &ParsedFile,
) -> (Vec<usize>, Set) {
    let mut next_frontier = Set::default();
    let mut next_pending = Vec::new();
    for index in pending {
        if !grow_declaration(
            &declarations[index],
            frontier,
            work,
            &mut next_frontier,
            known_names,
            parsed,
        ) {
            next_pending.push(index);
        }
    }
    (next_pending, next_frontier)
}

fn expand_related(
    related: &Set,
    declarations: &[Declaration<'_>],
    mut pending: Vec<usize>,
    known_names: &Set,
    suffix: &[usize],
    parsed: &ParsedFile,
) -> Set {
    let mut work = related.clone();
    let mut frontier = related.clone();
    while !all_covered(&work, declarations, suffix) && !frontier.is_empty() {
        let (next_pending, next_frontier) = grow_pass(pending, declarations, &frontier, &mut work, known_names, parsed);
        pending = next_pending;
        frontier = next_frontier;
    }
    work
}

fn expand(related: &Set, pending: Vec<usize>, suffix: &[usize], state: &ModuleState<'_>) -> Set {
    expand_related(
        related,
        &state.declarations,
        pending,
        state.known_names(),
        suffix,
        state.parsed,
    )
}

fn dependencies(binding: Node<'_>, state: &ModuleState<'_>) -> Set {
    let fields = field_ids(state.parsed.language);
    let mut dependencies = Set::default();
    let mut cursor = binding.walk();
    if !cursor.goto_first_child() {
        return dependencies;
    }
    loop {
        let fid = cursor.field_id();
        if fid.is_some() && (fid == fields.value || fid == fields.right || fid == fields.type_field) {
            collect_identifiers_into(
                cursor.node(),
                state.parsed,
                Some(state.known_names()),
                &mut dependencies,
            );
        }
        if !cursor.goto_next_sibling() {
            break;
        }
    }
    dependencies
}

pub(super) fn reads_adjacent_dependencies(binding: Node<'_>, names: &Set, state: &ModuleState<'_>) -> bool {
    if state.known_names().is_empty() {
        return false;
    }
    let dependencies = dependencies(binding, state);
    if dependencies.is_empty() {
        return false;
    }
    let suffix = dependency_suffix(state, &dependencies);
    let related: Set = dependencies.union(names).cloned().collect();
    let expanded = expand(&related, suffix.clone(), &suffix, state);
    if all_covered(&expanded, &state.declarations, &suffix) {
        return true;
    }
    if suffix.len() == state.declarations.len() {
        return false;
    }
    let expanded = expand(&expanded, (0..state.declarations.len()).collect(), &suffix, state);
    all_covered(&expanded, &state.declarations, &suffix)
}
