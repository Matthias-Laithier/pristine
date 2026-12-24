use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use super::python::callback_names;
use super::script::{callback_use, identifier_uses};
use super::{Facts, Mutations, Params, mutation_finding};
use crate::reports::findings::Finding;
use crate::syntax::ParsedFile;
use crate::syntax::python_scopes::own_nodes;

fn first_mutations<'a>(parsed: &'a ParsedFile, function: Node<'a>, params: &Params, facts: &Facts) -> Mutations<'a> {
    let mut first: FxHashMap<&str, Node<'a>> = FxHashMap::default();
    for node in own_nodes(function, facts.scopes, Some(facts.scan_kinds)) {
        if let Some(name) = (facts.mutation)(parsed, node, params) {
            first.entry(name).or_insert(node);
        }
    }
    if first.is_empty() {
        return Vec::new();
    }
    let rebound = (facts.rebound)(parsed, function);
    let mut mutations: Mutations<'a> = first.into_iter().filter(|(name, _)| !rebound.contains(*name)).collect();
    mutations.sort_by_key(|(_, node)| (node.start_byte(), node.end_byte()));
    mutations
}

fn emit<'a>(parsed: &'a ParsedFile, candidates: Vec<(&'a str, Mutations<'a>)>) -> Vec<Finding> {
    candidates
        .into_iter()
        .flat_map(|(name, mutations)| {
            mutations
                .into_iter()
                .map(move |(parameter, node)| mutation_finding(&parsed.path, node, name, parameter))
        })
        .collect()
}

fn collect<'a>(
    parsed: &'a ParsedFile,
    facts: &Facts,
    functions: Vec<(Node<'a>, &'a str)>,
    shadowed: &FxHashSet<&str>,
) -> Vec<(Node<'a>, &'a str, Mutations<'a>)> {
    let mut candidates = Vec::new();
    for (function, name) in functions {
        let params = (facts.parameters)(parsed, function, shadowed);
        if params.declared.is_empty() {
            continue;
        }
        let first = first_mutations(parsed, function, &params, facts);
        if !first.is_empty() {
            candidates.push((function, name, first));
        }
    }
    candidates
}

fn kept<'a>(
    parsed: &'a ParsedFile,
    facts: &Facts,
    candidates: Vec<(Node<'a>, &'a str, Mutations<'a>)>,
) -> Vec<(&'a str, Mutations<'a>)> {
    if facts.python {
        let callbacks = callback_names(parsed);
        candidates
            .into_iter()
            .filter(|(_, name, _)| !callbacks.contains(name))
            .map(|(_, name, first)| (name, first))
            .collect()
    } else {
        let uses = identifier_uses(parsed);
        candidates
            .into_iter()
            .filter(|(function, name, _)| !callback_use(&uses, *function, name))
            .map(|(_, name, first)| (name, first))
            .collect()
    }
}

pub(super) fn check(parsed: &ParsedFile, facts: &Facts) -> Vec<Finding> {
    if !(facts.candidate)(parsed) {
        return Vec::new();
    }
    let functions = (facts.functions)(parsed);
    if functions.is_empty() {
        return Vec::new();
    }
    let shadowed = facts.shadowed.map(|compute| compute(parsed)).unwrap_or_default();
    let candidates = collect(parsed, facts, functions, &shadowed);
    if candidates.is_empty() {
        return Vec::new();
    }
    emit(parsed, kept(parsed, facts, candidates))
}
