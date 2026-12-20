use tree_sitter::Node;

use crate::checks::core::placement::cohesion::shared::Set;
use crate::syntax::ParsedFile;

use super::bindings::{Declaration, ModuleState};
use super::references::{collect_identifiers, field_children};

const REFERENCE_FIELDS: &[&str] = &["value", "right", "type"];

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

fn grow_declaration(
    declaration: &Declaration<'_>,
    work: &mut Set,
    known_names: &Set,
    parsed: &ParsedFile,
) -> (bool, bool) {
    let name_matched = !work.is_disjoint(&declaration.names);
    let source_matches = declaration
        .source_text
        .is_none_or(|source| work.iter().any(|name| source.contains(name)));
    if !name_matched && !source_matches {
        return (false, false);
    }
    let references = declaration.references(parsed);
    if !name_matched && work.is_disjoint(references) {
        return (false, false);
    }
    let before = work.len();
    work.extend(declaration.names.iter().cloned());
    work.extend(references.intersection(known_names).cloned());
    (true, work.len() > before)
}

fn grow_pass(
    pending: Vec<usize>,
    declarations: &[Declaration<'_>],
    work: &mut Set,
    known_names: &Set,
    parsed: &ParsedFile,
) -> (Vec<usize>, bool) {
    let mut grown = false;
    let mut next_pending = Vec::new();
    for index in pending {
        let (matched, did_grow) = grow_declaration(&declarations[index], work, known_names, parsed);
        if !matched {
            next_pending.push(index);
            continue;
        }
        grown |= did_grow;
    }
    (next_pending, grown)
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
    while !all_covered(&work, declarations, suffix) {
        let (next_pending, grown) = grow_pass(pending, declarations, &mut work, known_names, parsed);
        if !grown {
            break;
        }
        pending = next_pending;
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
    let mut dependencies = Set::default();
    for field in REFERENCE_FIELDS {
        for child in field_children(binding, field) {
            dependencies.extend(collect_identifiers(child, state.parsed, Some(state.known_names())));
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
