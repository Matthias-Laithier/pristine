mod graph;
mod tarjan;

use std::collections::BTreeMap;

use rustc_hash::FxHashMap;

use crate::reports::findings::{Finding, FindingKind, Severity};

use self::graph::ModuleGraph;

pub use self::graph::{DependencyEdge, TriageSlice};

pub struct RankedGroups {
    pub backing: Vec<Finding>,
    pub slices: Vec<TriageSlice>,
    pub errors: usize,
    pub verification_findings: usize,
    pub counts: FxHashMap<String, usize>,
}

type ContiguousScan = (Vec<TriageSlice>, usize, usize, FxHashMap<String, usize>);

fn is_path_sorted(findings: &[Finding]) -> bool {
    findings.windows(2).all(|pair| pair[0].path <= pair[1].path)
}

fn owned_counts(counts: FxHashMap<&str, usize>) -> BTreeMap<String, usize> {
    counts
        .into_iter()
        .map(|(check_id, count)| (check_id.to_string(), count))
        .collect()
}

fn chunk_counts<'a>(
    chunk: &'a [Finding],
    counts: &mut FxHashMap<&'a str, usize>,
) -> (FxHashMap<&'a str, usize>, FxHashMap<&'a str, usize>, usize) {
    let mut fix: FxHashMap<&str, usize> = FxHashMap::default();
    let mut verify: FxHashMap<&str, usize> = FxHashMap::default();
    let mut errors = 0usize;
    for finding in chunk {
        if finding.severity == Severity::Error {
            errors += 1;
        }
        let check_id = finding.check_id.as_str();
        *counts.entry(check_id).or_insert(0) += 1;
        let target = if finding.kind == FindingKind::Code {
            &mut fix
        } else {
            &mut verify
        };
        *target.entry(check_id).or_insert(0) += 1;
    }
    (fix, verify, errors)
}

fn scan_contiguous(findings: &[Finding]) -> ContiguousScan {
    let mut slices = Vec::new();
    let mut counts: FxHashMap<&str, usize> = FxHashMap::default();
    let mut total_errors = 0usize;
    let mut total_ver = 0usize;
    let mut start = 0usize;

    for chunk in findings.chunk_by(|left, right| left.path == right.path) {
        let (fix_counts, verify_counts, errors) = chunk_counts(chunk, &mut counts);
        total_errors += errors;
        total_ver += verify_counts.values().sum::<usize>();
        let end = start + chunk.len();
        slices.push(TriageSlice {
            path: chunk[0].path.clone(),
            start,
            end,
            fix_counts: owned_counts(fix_counts),
            verify_counts: owned_counts(verify_counts),
            errors,
        });
        start = end;
    }

    let counts = counts
        .into_iter()
        .map(|(check_id, count)| (check_id.to_string(), count))
        .collect();
    (slices, total_errors, total_ver, counts)
}

fn scan_ranked(findings: &[Finding]) -> (Vec<Finding>, ContiguousScan) {
    if is_path_sorted(findings) {
        return (findings.to_vec(), scan_contiguous(findings));
    }
    let mut by_path: BTreeMap<&str, Vec<Finding>> = BTreeMap::new();
    for finding in findings {
        by_path.entry(finding.path.as_str()).or_default().push(finding.clone());
    }
    let backing: Vec<Finding> = by_path.into_values().flatten().collect();
    let scan = scan_contiguous(&backing);
    (backing, scan)
}

fn topo_order(slices: Vec<TriageSlice>, edges: &[DependencyEdge]) -> Vec<TriageSlice> {
    let paths: Vec<String> = slices.iter().map(|slice| slice.path.clone()).collect();
    ModuleGraph::build(&paths, edges).order(slices)
}

fn order_by_density(slices: Vec<TriageSlice>) -> Vec<TriageSlice> {
    let mut buckets: BTreeMap<usize, Vec<TriageSlice>> = BTreeMap::new();
    for slice in slices {
        buckets.entry(slice.fix_counts.len()).or_default().push(slice);
    }
    buckets.into_values().rev().flatten().collect()
}

pub fn ranked_groups(findings: &[Finding], edges: Option<&[DependencyEdge]>, order: &str) -> RankedGroups {
    let (backing, (slices, errors, verification_findings, counts)) = scan_ranked(findings);
    let slices = match edges.filter(|_| order == "topo") {
        Some(edges) => topo_order(slices, edges),
        None => order_by_density(slices),
    };
    RankedGroups {
        backing,
        slices,
        errors,
        verification_findings,
        counts,
    }
}
