use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::checks::core::placement::cohesion::module::findings::{Facts, module_finding};
use crate::checks::core::placement::cohesion::module::input::{
    Directories, Incoming, allowed_sources, cached_facts, excluded, extract_missing_facts, facts_for_path,
    skip_target_path,
};
use crate::checks::core::placement::cohesion::module::symbols::SymbolCache;
use crate::checks::core::placement::common::directory_of;
use crate::checks::definitions::PathCheckContext;
use crate::imports::edges::ImportEdge;
use crate::imports::repository::session::ImportGraph;
use crate::reports::findings::Finding;

const MIN_CLUSTER_SIZE: usize = 2;

pub(super) type Candidates<'a> = Vec<(&'a str, Vec<&'a ImportEdge>)>;
pub(super) type PreCandidate<'ctx, 'graph> = (&'graph str, Vec<&'graph ImportEdge>, Facts<'ctx>);

fn all_one_directory(edges: &[&ImportEdge]) -> bool {
    let Some(first) = edges.first().map(|edge| directory_of(&edge.source)) else {
        return true;
    };
    edges.iter().all(|edge| directory_of(&edge.source) == first)
}

fn one_directory(edges: &[&ImportEdge], dirs: &Directories<'_>) -> bool {
    let Some(first) = edges.first().and_then(|edge| dirs.get(edge.source.as_str())) else {
        return true;
    };
    edges.iter().all(|edge| dirs.get(edge.source.as_str()) == Some(first))
}

pub(super) fn checked_paths<'a>(ctx: &'a PathCheckContext<'_>) -> FxHashSet<&'a str> {
    ctx.files
        .iter()
        .filter(|path| {
            !path.ends_with("__init__.py")
                && !path.ends_with(".d.ts")
                && !excluded(path)
                && !skip_target_path(path, ctx.outcomes)
        })
        .map(String::as_str)
        .collect()
}

fn pre_candidate_for<'ctx, 'graph>(
    ctx: &'ctx PathCheckContext,
    graph: &'graph ImportGraph,
    path: &'graph str,
    edges: Vec<&'graph ImportEdge>,
) -> Option<PreCandidate<'ctx, 'graph>> {
    if edges.len() < MIN_CLUSTER_SIZE || all_one_directory(&edges) {
        return None;
    }
    let source = graph.sources.get(path)?;
    let file_facts = facts_for_path(ctx, path, source)?;
    file_facts.0.contains('|').then_some((path, edges, file_facts))
}

pub(super) fn collect_pre_candidates<'ctx, 'graph>(
    ctx: &'ctx PathCheckContext,
    graph: &'graph ImportGraph,
    raw: Incoming<'graph>,
) -> Vec<PreCandidate<'ctx, 'graph>> {
    if raw.len() >= 8 {
        return raw
            .into_par_iter()
            .filter_map(|(path, edges)| pre_candidate_for(ctx, graph, path, edges))
            .collect();
    }
    raw.into_iter()
        .filter_map(|(path, edges)| pre_candidate_for(ctx, graph, path, edges))
        .collect()
}

pub(super) fn filter_candidates<'ctx, 'graph>(
    ctx: &'ctx PathCheckContext,
    graph: &'graph ImportGraph,
    pre: Vec<PreCandidate<'ctx, 'graph>>,
    facts: &mut FxHashMap<&'graph str, Facts<'ctx>>,
) -> (Candidates<'graph>, Directories<'graph>) {
    let needed_sources: FxHashSet<&'graph str> = pre
        .iter()
        .flat_map(|(_, edges, _)| edges.iter())
        .map(|edge| edge.source.as_str())
        .collect();
    let allowed = allowed_sources(needed_sources, &graph.sources, ctx.outcomes);
    let dirs: Directories<'graph> = allowed.iter().map(|&source| (source, directory_of(source))).collect();
    let mut candidates = Vec::new();
    for (path, mut edges, file_facts) in pre {
        edges.retain(|edge| allowed.contains(edge.source.as_str()));
        if edges.len() < MIN_CLUSTER_SIZE || one_directory(&edges, &dirs) {
            continue;
        }
        facts.insert(path, file_facts);
        candidates.push((path, edges));
    }
    (candidates, dirs)
}

pub(super) fn load_needed_facts<'ctx, 'graph>(
    ctx: &'ctx PathCheckContext,
    graph: &'graph ImportGraph,
    candidates: &Candidates<'graph>,
    facts: &mut FxHashMap<&'graph str, Facts<'ctx>>,
) {
    let needed: FxHashSet<&'graph str> = candidates
        .iter()
        .filter(|(path, _)| !path.ends_with(".py"))
        .flat_map(|(_, edges)| edges.iter())
        .map(|edge| edge.source.as_str())
        .filter(|path| !facts.contains_key(*path))
        .collect();
    let mut uncached = Vec::new();
    for path in needed {
        if let Some(cached) = cached_facts(ctx, path) {
            facts.insert(path, cached);
        } else if let Some(source) = graph.sources.get(path) {
            uncached.push((path, source));
        }
    }
    facts.extend(extract_missing_facts(ctx, uncached));
}

pub(super) fn candidate_findings<'ctx, 'graph>(
    ctx: &'ctx PathCheckContext,
    graph: &'graph ImportGraph,
    candidates: &Candidates<'graph>,
    facts: &FxHashMap<&'graph str, Facts<'ctx>>,
    dirs: &Directories<'graph>,
) -> Vec<Finding> {
    let mut findings: Vec<Finding> = candidates
        .par_iter()
        .map_init(
            || SymbolCache::new(ctx),
            |symbols, (path, edges)| module_finding(path, &facts[path].0, edges, &graph.sources, facts, dirs, symbols),
        )
        .flatten()
        .collect();
    findings.sort_by(|first, second| first.path.cmp(&second.path));
    findings
}
