use std::collections::BTreeMap;

use rustc_hash::{FxHashMap, FxHashSet};

use crate::reports::findings::{Finding, FindingKind, Severity};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DependencyEdge {
    pub source: String,
    pub target: String,
}

#[derive(Debug, Clone)]
pub struct TriageSlice {
    pub path: String,
    pub start: usize,
    pub end: usize,
    pub fix_counts: BTreeMap<String, usize>,
    pub verify_counts: BTreeMap<String, usize>,
    pub errors: usize,
}

pub struct RankedGroups {
    pub backing: Vec<Finding>,
    pub slices: Vec<TriageSlice>,
    pub errors: usize,
    pub verification_findings: usize,
    pub counts: FxHashMap<String, usize>,
}

fn scan_contiguous(findings: &[Finding]) -> Option<(Vec<TriageSlice>, usize, usize, FxHashMap<String, usize>)> {
    if findings.is_empty() {
        return Some((Vec::new(), 0, 0, FxHashMap::default()));
    }
    let mut slices = Vec::new();
    let mut counts: FxHashMap<String, usize> = FxHashMap::default();
    let mut cur_path = findings[0].path.as_str();
    let mut start = 0usize;
    let mut cur_fix: BTreeMap<String, usize> = BTreeMap::new();
    let mut cur_ver: BTreeMap<String, usize> = BTreeMap::new();
    let mut cur_errors = 0usize;
    let mut total_errors = 0usize;
    let mut total_ver = 0usize;

    for (i, finding) in findings.iter().enumerate() {
        let path = finding.path.as_str();
        if path < cur_path {
            return None;
        }
        if path != cur_path {
            total_errors += cur_errors;
            slices.push(TriageSlice {
                path: cur_path.to_string(),
                start,
                end: i,
                fix_counts: std::mem::take(&mut cur_fix),
                verify_counts: std::mem::take(&mut cur_ver),
                errors: cur_errors,
            });
            cur_path = path;
            start = i;
            cur_errors = 0;
        }
        if finding.severity == Severity::Error {
            cur_errors += 1;
        }
        *counts.entry(finding.check_id.clone()).or_insert(0) += 1;
        if finding.kind == FindingKind::Code {
            *cur_fix.entry(finding.check_id.clone()).or_insert(0) += 1;
        } else {
            total_ver += 1;
            *cur_ver.entry(finding.check_id.clone()).or_insert(0) += 1;
        }
    }

    total_errors += cur_errors;
    slices.push(TriageSlice {
        path: cur_path.to_string(),
        start,
        end: findings.len(),
        fix_counts: cur_fix,
        verify_counts: cur_ver,
        errors: cur_errors,
    });
    Some((slices, total_errors, total_ver, counts))
}

fn build_graph(paths: &[String], edges: &[DependencyEdge]) -> (Vec<FxHashSet<usize>>, Vec<usize>) {
    let mut node_id: FxHashMap<String, usize> = FxHashMap::default();
    let mut adj: Vec<FxHashSet<usize>> = Vec::with_capacity(paths.len());
    let mut in_degree: Vec<usize> = vec![0; paths.len()];

    for (idx, p) in paths.iter().enumerate() {
        node_id.insert(p.clone(), idx);
        adj.push(FxHashSet::default());
    }

    let intern = |name: &str,
                      node_id: &mut FxHashMap<String, usize>,
                      adj: &mut Vec<FxHashSet<usize>>,
                      in_degree: &mut Vec<usize>|
     -> usize {
        if let Some(&id) = node_id.get(name) {
            return id;
        }
        let nid = adj.len();
        node_id.insert(name.to_string(), nid);
        adj.push(FxHashSet::default());
        in_degree.push(0);
        nid
    };

    for edge in edges {
        let sid = intern(&edge.source, &mut node_id, &mut adj, &mut in_degree);
        let did = intern(&edge.target, &mut node_id, &mut adj, &mut in_degree);
        if sid != did && adj[sid].insert(did) {
            in_degree[did] += 1;
        }
    }
    (adj, in_degree)
}

fn tarjan_ranks(adj: &[FxHashSet<usize>]) -> Vec<i64> {
    let n = adj.len();
    let mut index = vec![-1i64; n];
    let mut lowlink = vec![0i64; n];
    let mut on_stack = vec![false; n];
    let mut ranks = vec![-1i64; n];
    let mut scc_stack: Vec<usize> = Vec::new();
    let mut next_idx = 0i64;

    let adj_vecs: Vec<Vec<usize>> = adj.iter().map(|s| s.iter().copied().collect()).collect();

    for start in 0..n {
        if index[start] != -1 {
            continue;
        }
        let mut call_stack: Vec<(usize, usize)> = Vec::new();
        index[start] = next_idx;
        lowlink[start] = next_idx;
        next_idx += 1;
        on_stack[start] = true;
        scc_stack.push(start);
        call_stack.push((start, 0));

        while let Some((node, pos)) = call_stack.last_mut() {
            let u = *node;
            if *pos < adj_vecs[u].len() {
                let target = adj_vecs[u][*pos];
                *pos += 1;
                if index[target] == -1 {
                    index[target] = next_idx;
                    lowlink[target] = next_idx;
                    next_idx += 1;
                    on_stack[target] = true;
                    scc_stack.push(target);
                    call_stack.push((target, 0));
                } else if on_stack[target] && index[target] < lowlink[u] {
                    lowlink[u] = index[target];
                }
            } else {
                call_stack.pop();
                if let Some(&(parent, _)) = call_stack.last() {
                    if lowlink[u] < lowlink[parent] {
                        lowlink[parent] = lowlink[u];
                    }
                }
                if lowlink[u] == index[u] {
                    if scc_stack.last() == Some(&u) {
                        scc_stack.pop();
                        on_stack[u] = false;
                        let rank = adj_vecs[u]
                            .iter()
                            .filter_map(|&t| if ranks[t] >= 0 { Some(ranks[t] + 1) } else { None })
                            .max()
                            .unwrap_or(0);
                        ranks[u] = rank;
                    } else {
                        let mut members = vec![u];
                        on_stack[u] = false;
                        while let Some(w) = scc_stack.pop() {
                            on_stack[w] = false;
                            if w == u {
                                break;
                            }
                            members.push(w);
                        }
                        let rank = members
                            .iter()
                            .flat_map(|&m| adj_vecs[m].iter())
                            .filter_map(|&t| if ranks[t] >= 0 { Some(ranks[t] + 1) } else { None })
                            .max()
                            .unwrap_or(0);
                        for m in members {
                            ranks[m] = rank;
                        }
                    }
                }
            }
        }
    }
    ranks
}

pub fn ranked_groups(findings: &[Finding], edges: Option<&[DependencyEdge]>, order: &str) -> RankedGroups {
    if findings.is_empty() {
        return RankedGroups {
            backing: Vec::new(),
            slices: Vec::new(),
            errors: 0,
            verification_findings: 0,
            counts: FxHashMap::default(),
        };
    }

    let (backing, slices, errors, verification_findings, counts) =
        if let Some((slices, errors, ver, counts)) = scan_contiguous(findings) {
            (findings.to_vec(), slices, errors, ver, counts)
        } else {
            let mut by_path: BTreeMap<String, Vec<Finding>> = BTreeMap::new();
            for f in findings {
                by_path.entry(f.path.clone()).or_default().push(f.clone());
            }
            let backing: Vec<Finding> = by_path.into_values().flatten().collect();
            let (slices, errors, ver, counts) = scan_contiguous(&backing).unwrap();
            (backing, slices, errors, ver, counts)
        };

    let ordered_slices = if order == "topo" {
        if let Some(edges) = edges {
            let paths: Vec<String> = slices.iter().map(|s| s.path.clone()).collect();
            let (adj, in_deg) = build_graph(&paths, edges);
            let ranks = tarjan_ranks(&adj);
            let mut indices: Vec<usize> = (0..slices.len()).collect();
            indices.sort_by(|&a, &b| {
                ranks[a]
                    .cmp(&ranks[b])
                    .then_with(|| in_deg[b].cmp(&in_deg[a]))
                    .then_with(|| slices[b].fix_counts.len().cmp(&slices[a].fix_counts.len()))
                    .then_with(|| slices[a].path.cmp(&slices[b].path))
            });
            indices.into_iter().map(|i| slices[i].clone()).collect()
        } else {
            order_by_density(slices)
        }
    } else {
        order_by_density(slices)
    };

    RankedGroups {
        backing,
        slices: ordered_slices,
        errors,
        verification_findings,
        counts,
    }
}

fn order_by_density(slices: Vec<TriageSlice>) -> Vec<TriageSlice> {
    let mut buckets: BTreeMap<usize, Vec<TriageSlice>> = BTreeMap::new();
    for s in slices {
        buckets.entry(s.fix_counts.len()).or_default().push(s);
    }
    buckets.into_values().rev().flatten().collect()
}
