use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::cli::architecture::graph::{contract_exclude_patterns, directory_graph, scoped_graph};
use crate::cli::architecture::layers::condensed_layers;
use crate::cli::architecture::types::{ArchitectureBackend, ImportEdge, ScopedGraph};
use crate::contract::Contract;

const TOP_HUB_LIMIT: usize = 10;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct HubMetric {
    pub path: String,
    pub in_degree: usize,
    pub out_degree: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ContractSummary {
    pub source: String,
    pub exclude: Vec<String>,
    pub service_dirs: Vec<String>,
    pub layers: Vec<String>,
    pub isolated: Vec<String>,
    pub boundaries: usize,
    pub forbidden_imports: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ArchitectureMap {
    pub production_files: usize,
    pub test_files: usize,
    pub directories: usize,
    pub edges: usize,
    pub directory_layers: Vec<Vec<String>>,
    pub top_hubs: Vec<HubMetric>,
    pub cycles: Vec<Vec<String>>,
    pub contract: Option<ContractSummary>,
}

#[derive(Debug, Clone)]
pub struct MapOptions {
    pub path: PathBuf,
    pub json: bool,
}

impl Default for MapOptions {
    fn default() -> Self {
        Self {
            path: PathBuf::from("."),
            json: false,
        }
    }
}

pub fn compute_hubs(prod_files: &[String], prod_edges: &[ImportEdge]) -> Vec<HubMetric> {
    let (in_degree, out_degree) = degrees(prod_edges);
    let mut ranked: Vec<&String> = prod_files
        .iter()
        .filter(|path| in_degree.get(*path).copied().unwrap_or(0) > 0)
        .collect();
    ranked.sort_by(|first, second| hub_order(first, second, &in_degree, &out_degree));
    ranked
        .into_iter()
        .take(TOP_HUB_LIMIT)
        .map(|path| HubMetric {
            path: path.to_string(),
            in_degree: in_degree.get(path).copied().unwrap_or(0),
            out_degree: out_degree.get(path).copied().unwrap_or(0),
        })
        .collect()
}

pub fn contract_summary(contract: &Contract) -> Option<ContractSummary> {
    Some(ContractSummary {
        source: contract.source_path.clone()?,
        exclude: contract.exclude.clone(),
        service_dirs: contract.service_dirs.clone(),
        layers: contract.layers.clone(),
        isolated: contract.isolated.clone(),
        boundaries: contract.boundaries.len(),
        forbidden_imports: contract.forbidden_imports.len(),
    })
}

pub fn build_map(target: &Path, contract: &Contract, backend: &dyn ArchitectureBackend) -> ArchitectureMap {
    let excludes = contract_exclude_patterns(Some(contract));
    atlas_from_scoped(scoped_graph(target, &excludes, backend), contract)
}

fn degrees(prod_edges: &[ImportEdge]) -> (BTreeMap<String, usize>, BTreeMap<String, usize>) {
    let pairs: BTreeSet<(String, String)> = prod_edges
        .iter()
        .map(|edge| (edge.source.clone(), edge.target.clone()))
        .collect();
    let mut in_degree: BTreeMap<String, usize> = BTreeMap::new();
    let mut out_degree: BTreeMap<String, usize> = BTreeMap::new();
    for (source, target) in pairs {
        *out_degree.entry(source).or_default() += 1;
        *in_degree.entry(target).or_default() += 1;
    }
    (in_degree, out_degree)
}

fn hub_order(
    first: &str,
    second: &str,
    in_degree: &BTreeMap<String, usize>,
    out_degree: &BTreeMap<String, usize>,
) -> std::cmp::Ordering {
    let first_in = in_degree.get(first).copied().unwrap_or(0);
    let second_in = in_degree.get(second).copied().unwrap_or(0);
    let first_out = out_degree.get(first).copied().unwrap_or(0);
    let second_out = out_degree.get(second).copied().unwrap_or(0);
    second_in
        .cmp(&first_in)
        .then_with(|| second_out.cmp(&first_out))
        .then_with(|| first.cmp(second))
}

fn atlas_from_scoped(scoped: ScopedGraph, contract: &Contract) -> ArchitectureMap {
    let directories = directory_graph(&scoped.prod_files, &scoped.prod_edges);
    let (directory_layers, cycles) = condensed_layers(&directories);
    ArchitectureMap {
        production_files: scoped.prod_files.len(),
        test_files: scoped.test_files.len(),
        directories: directories.len(),
        edges: scoped.prod_edges.len(),
        directory_layers,
        top_hubs: compute_hubs(&scoped.prod_files, &scoped.prod_edges),
        cycles,
        contract: contract_summary(contract),
    }
}
