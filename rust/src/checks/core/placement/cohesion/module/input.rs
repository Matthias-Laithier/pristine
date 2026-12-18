use rustc_hash::FxHashMap;
use tree_sitter::Tree;

use crate::checks::core::placement::cohesion::shared::script_clusters;
use crate::checks::core::placement::common::{base_name, dir_of, is_test_directory, is_test_name};
use crate::checks::definitions::PathCheckContext;
use crate::imports::barrels::{SCRIPT_INDEX_NAMES, is_pure_barrel_source};
use crate::imports::edges::{ImportEdge, SourceFile};
use crate::imports::script_imports::targets::SCRIPT_SUFFIXES;
use crate::reports::outcomes::{CohesionFacts, Outcome};

use super::findings::Facts;
use super::python::{python_clusters, python_clusters_with_tree};
use super::rust::{exempt_path as exempt_rust_path, pure_barrel as pure_rust_barrel, rust_facts, rust_facts_with_tree};
use super::symbols::encoded_script_imports;

pub(crate) type Incoming<'a> = FxHashMap<&'a str, Vec<&'a ImportEdge>>;
pub(crate) type Directories<'a> = FxHashMap<&'a str, &'a str>;

const MIN_PUBLIC: usize = 4;

fn source_allowed<'a>(
    source: &'a str,
    sources: &FxHashMap<String, SourceFile>,
    eligible: &mut FxHashMap<&'a str, bool>,
) -> bool {
    *eligible.entry(source).or_insert_with(|| {
        !excluded(source)
            && sources.get(source).is_some_and(|source| {
                !is_pure_barrel_source(source) && (!source.path.ends_with(".rs") || !pure_rust_barrel(source.text()))
            })
    })
}

pub(crate) fn incoming_edges<'a>(
    sources: &'a FxHashMap<String, SourceFile>,
    edges: &'a [ImportEdge],
    outcomes: &FxHashMap<String, Outcome>,
) -> Incoming<'a> {
    let mut eligible = FxHashMap::default();
    let mut incoming = Incoming::default();
    for edge in edges {
        if edge.source == edge.target || skip_target(edge, outcomes) {
            continue;
        }
        if source_allowed(edge.source.as_str(), sources, &mut eligible) {
            incoming.entry(edge.target.as_str()).or_default().push(edge);
        }
    }
    incoming
}

fn skip_target(edge: &ImportEdge, outcomes: &FxHashMap<String, Outcome>) -> bool {
    match outcomes.get(edge.target.as_str()) {
        Some(Outcome::Checked(outcome)) => outcome
            .cohesion_facts
            .as_ref()
            .is_some_and(|facts| !facts.0.contains('|')),
        _ => false,
    }
}

pub(crate) fn one_directory(edges: &[&ImportEdge], dirs: &Directories<'_>) -> bool {
    let Some(first) = edges.first().and_then(|edge| dirs.get(edge.source.as_str())) else {
        return true;
    };
    edges.iter().all(|edge| dirs.get(edge.source.as_str()) == Some(first))
}

pub(crate) fn facts_for_path<'a>(ctx: &'a PathCheckContext, path: &str, source: &SourceFile) -> Option<Facts<'a>> {
    match ctx.outcomes.get(path) {
        Some(Outcome::Checked(outcome)) => match &outcome.cohesion_facts {
            Some(facts) => Some(std::borrow::Cow::Borrowed(facts)),
            None => extract_cohesion_facts_with_script_specs(path, source.text(), &outcome.script_specs)
                .map(std::borrow::Cow::Owned),
        },
        _ => extract_cohesion_facts(path, source.text()).map(std::borrow::Cow::Owned),
    }
}

pub(crate) fn excluded(path: &str) -> bool {
    let name = base_name(path);
    SCRIPT_INDEX_NAMES.contains(&name)
        || is_test_directory(dir_of(path))
        || is_test_name(name)
        || exempt_rust_path(path)
}

fn worker_facts_with_optional_tree(
    path: &str,
    text: &str,
    specs: Option<&[(String, usize)]>,
    tree: Option<&Tree>,
) -> Option<CohesionFacts> {
    if excluded(path) {
        return None;
    }
    if path.ends_with(".rs") {
        return tree.map_or_else(|| rust_facts(path, text), |tree| rust_facts_with_tree(path, text, tree));
    }
    if path.ends_with(".py") && !path.ends_with("__init__.py") {
        let clusters = tree.map_or_else(|| python_clusters(text), |tree| python_clusters_with_tree(text, tree));
        return Some((clusters, String::new()));
    }
    if SCRIPT_SUFFIXES.iter().any(|suffix| path.ends_with(suffix)) && !path.ends_with(".d.ts") {
        return Some((script_clusters(text, MIN_PUBLIC), encoded_script_imports(text, specs)));
    }
    None
}

pub fn extract_cohesion_facts(path: &str, text: &str) -> Option<CohesionFacts> {
    worker_facts_with_optional_tree(path, text, None, None)
}

pub fn extract_cohesion_facts_with_script_specs(
    path: &str,
    text: &str,
    specs: &[(String, usize)],
) -> Option<CohesionFacts> {
    worker_facts_with_optional_tree(path, text, Some(specs), None)
}

pub fn extract_cohesion_facts_with_tree(path: &str, text: &str, tree: &Tree) -> Option<CohesionFacts> {
    if SCRIPT_SUFFIXES.iter().any(|suffix| path.ends_with(suffix)) {
        return worker_facts_with_optional_tree(path, text, None, None);
    }
    worker_facts_with_optional_tree(path, text, None, Some(tree))
}
