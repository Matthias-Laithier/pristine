use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Tree;

use crate::checks::core::placement::cohesion::shared::script_clusters;
use crate::checks::core::placement::common::{
    base_name, dir_of, is_cfg_test_attribute, is_test_directory, is_test_name,
};
use crate::checks::definitions::PathCheckContext;
use crate::imports::barrels::{SCRIPT_INDEX_NAMES, is_pure_barrel_source};
use crate::imports::edges::{ImportEdge, SourceFile};
use crate::imports::script_imports::targets::SCRIPT_SUFFIXES;
use crate::reports::outcomes::{CohesionFacts, Outcome};
use crate::syntax::{is_rust_test_attribute, node_text};

use super::findings::Facts;
use super::python::{python_clusters, python_clusters_with_tree};
use super::rust::{exempt_path as exempt_rust_path, pure_barrel as pure_rust_barrel, rust_facts, rust_facts_with_tree};
use super::symbols::encoded_script_imports;

pub(crate) type Incoming<'a> = FxHashMap<&'a str, Vec<&'a ImportEdge>>;
pub(crate) type Directories<'a> = FxHashMap<&'a str, &'a str>;

const MIN_PUBLIC: usize = 4;
const PARALLEL_BARREL_THRESHOLD: usize = 8;

pub(crate) fn is_pure_rust_barrel_with_tree(text: &str, tree: &Tree) -> bool {
    if !text.contains("use") || tree.root_node().has_error() {
        return false;
    }
    let mut cursor = tree.root_node().walk();
    let (mut is_test, mut has_use) = (false, false);
    for child in tree.root_node().named_children(&mut cursor) {
        let kind = child.kind();
        if kind == "inner_attribute_item" && is_cfg_test_attribute(node_text(text, child)) {
            return false;
        }
        if matches!(kind, "attribute_item" | "inner_attribute_item") {
            is_test |= is_rust_test_attribute(node_text(text, child));
            continue;
        }
        if matches!(kind, "line_comment" | "block_comment") || std::mem::replace(&mut is_test, false) {
            continue;
        }
        if kind == "use_declaration" {
            has_use = true;
        } else if !(kind == "mod_item" && child.child_by_field_name("body").is_none()) {
            return false;
        }
    }
    has_use
}

fn cached_pure_rust_barrel(outcomes: &FxHashMap<String, Outcome>, path: &str) -> Option<bool> {
    let Outcome::Checked(outcome) = outcomes.get(path)? else {
        return None;
    };
    outcome.rust_pure_barrel.or_else(|| {
        outcome
            .cohesion_facts
            .as_ref()
            .is_some_and(|(c, _)| !c.is_empty())
            .then_some(false)
    })
}

fn is_pure_rust_barrel(source: &SourceFile, outcomes: &FxHashMap<String, Outcome>) -> bool {
    source.path.ends_with(".rs")
        && cached_pure_rust_barrel(outcomes, &source.path).unwrap_or_else(|| pure_rust_barrel(source.text()))
}

fn source_is_allowed(source: &SourceFile, outcomes: &FxHashMap<String, Outcome>) -> bool {
    !is_pure_barrel_source(source) && !is_pure_rust_barrel(source, outcomes)
}

pub(crate) fn allowed_sources<'a>(
    paths: FxHashSet<&'a str>,
    sources: &'a FxHashMap<String, SourceFile>,
    outcomes: &FxHashMap<String, Outcome>,
) -> FxHashSet<&'a str> {
    let list: Vec<&'a str> = paths.into_iter().collect();
    let keep = |path: &&'a str| sources.get(*path).is_some_and(|s| source_is_allowed(s, outcomes));
    if list.len() >= PARALLEL_BARREL_THRESHOLD {
        return list.into_par_iter().filter(keep).collect();
    }
    list.into_iter().filter(keep).collect()
}

pub(crate) fn raw_incoming_edges<'a>(
    sources: &'a FxHashMap<String, SourceFile>,
    edges: &'a [ImportEdge],
    targets: &FxHashSet<&str>,
) -> Incoming<'a> {
    let mut non_excluded = FxHashMap::default();
    let mut incoming = Incoming::default();
    for edge in edges {
        let target = edge.target.as_str();
        if edge.source == edge.target || !targets.contains(target) {
            continue;
        }
        let source = edge.source.as_str();
        let kept = *non_excluded
            .entry(source)
            .or_insert_with(|| !excluded(source) && sources.contains_key(source));
        if kept {
            incoming.entry(target).or_default().push(edge);
        }
    }
    incoming
}

pub(crate) fn skip_target_path(path: &str, outcomes: &FxHashMap<String, Outcome>) -> bool {
    match outcomes.get(path) {
        Some(Outcome::Checked(outcome)) => outcome
            .cohesion_facts
            .as_ref()
            .is_some_and(|facts| !facts.0.contains('|')),
        _ => false,
    }
}

pub(crate) fn cached_facts<'a>(ctx: &'a PathCheckContext, path: &str) -> Option<Facts<'a>> {
    let Outcome::Checked(outcome) = ctx.outcomes.get(path)? else {
        return None;
    };
    outcome.cohesion_facts.as_ref().map(std::borrow::Cow::Borrowed)
}

pub(crate) fn extract_missing_facts<'ctx, 'graph>(
    ctx: &'ctx PathCheckContext,
    uncached: Vec<(&'graph str, &'graph SourceFile)>,
) -> Vec<(&'graph str, Facts<'ctx>)> {
    let to_entry = |(path, source): (&'graph str, &'graph SourceFile)| {
        facts_for_path(ctx, path, source).map(|file_facts| (path, file_facts))
    };
    if uncached.len() >= 4 {
        return uncached.into_par_iter().filter_map(to_entry).collect();
    }
    uncached.into_iter().filter_map(to_entry).collect()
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
    let passed = (!SCRIPT_SUFFIXES.iter().any(|suffix| path.ends_with(suffix))).then_some(tree);
    worker_facts_with_optional_tree(path, text, None, passed)
}
