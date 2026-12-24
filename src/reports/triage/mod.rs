mod graph;
mod tarjan;

use std::borrow::Cow;
use std::collections::BTreeMap;

use rustc_hash::FxHashMap;

use crate::reports::findings::{Finding, FindingKind, Severity};

use self::graph::ModuleGraph;

pub use self::graph::{DependencyEdge, TriageSlice};

pub struct RankedGroups<'a> {
    pub backing: Cow<'a, [Finding]>,
    pub slices: Vec<TriageSlice>,
    pub errors: usize,
    pub verification_findings: usize,
    pub counts: FxHashMap<String, usize>,
}

type ContiguousScan = (Vec<TriageSlice>, usize, usize, FxHashMap<String, usize>);

fn is_path_sorted(findings: &[Finding]) -> bool {
    findings.windows(2).all(|pair| pair[0].path <= pair[1].path)
}

fn bump_count(counts: &mut BTreeMap<String, usize>, check_id: &str) {
    if let Some(count) = counts.get_mut(check_id) {
        *count += 1;
    } else {
        counts.insert(check_id.to_string(), 1);
    }
}

fn chunk_counts<'a>(
    chunk: &'a [Finding],
    counts: &mut FxHashMap<&'a str, usize>,
) -> (BTreeMap<String, usize>, BTreeMap<String, usize>, usize, usize) {
    let mut fix = BTreeMap::new();
    let mut verify = BTreeMap::new();
    let mut errors = 0usize;
    let mut ver_findings = 0usize;
    for finding in chunk {
        if finding.severity == Severity::Error {
            errors += 1;
        }
        let check_id = finding.check_id.as_str();
        *counts.entry(check_id).or_insert(0) += 1;
        if finding.kind == FindingKind::Code {
            bump_count(&mut fix, check_id);
        } else {
            ver_findings += 1;
            bump_count(&mut verify, check_id);
        }
    }
    (fix, verify, errors, ver_findings)
}

fn scan_contiguous(findings: &[Finding]) -> ContiguousScan {
    let mut slices = Vec::new();
    let mut counts: FxHashMap<&str, usize> = FxHashMap::default();
    let mut total_errors = 0usize;
    let mut total_ver = 0usize;
    let mut start = 0usize;

    for chunk in findings.chunk_by(|left, right| left.path == right.path) {
        let (fix_counts, verify_counts, errors, ver_findings) = chunk_counts(chunk, &mut counts);
        total_errors += errors;
        total_ver += ver_findings;
        let end = start + chunk.len();
        slices.push(TriageSlice {
            path: chunk[0].path.clone(),
            start,
            end,
            fix_counts,
            verify_counts,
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

fn topo_order(slices: Vec<TriageSlice>, edges: &[DependencyEdge]) -> Vec<TriageSlice> {
    let indices = ModuleGraph::build(&slices, edges).order_indices(&slices);
    let mut slots: Vec<Option<TriageSlice>> = slices.into_iter().map(Some).collect();
    indices.into_iter().filter_map(|index| slots[index].take()).collect()
}

fn order_by_density(slices: Vec<TriageSlice>) -> Vec<TriageSlice> {
    let mut buckets: BTreeMap<usize, Vec<TriageSlice>> = BTreeMap::new();
    for slice in slices {
        buckets.entry(slice.fix_counts.len()).or_default().push(slice);
    }
    buckets.into_values().rev().flatten().collect()
}

pub fn ranked_groups<'a>(findings: &'a [Finding], edges: Option<&[DependencyEdge]>, order: &str) -> RankedGroups<'a> {
    let mut backing = Cow::Borrowed(findings);
    if !is_path_sorted(findings) {
        backing.to_mut().sort_by(|left, right| left.path.cmp(&right.path));
    }
    let (slices, errors, verification_findings, counts) = scan_contiguous(&backing);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranking_keeps_order_within_paths_and_borrows_sorted_reports() {
        let code = |path, line| Finding::code(path, line, "STR-1", Severity::Error, "example");
        let input = [code("b.rs", 9), code("a.rs", 2), code("b.rs", 1)];
        let ranked = ranked_groups(&input, None, "density");
        let sorted = [code("a.rs", 2), code("b.rs", 9), code("b.rs", 1)];
        assert_eq!(&*ranked.backing, &sorted);
        let reranked = ranked_groups(&sorted, None, "density");
        assert!(matches!(reranked.backing, Cow::Borrowed(_)));
        assert_eq!(ranked.slices[0].path, "a.rs");
        assert_eq!(reranked.slices[1].fix_counts["STR-1"], 2);
    }

    #[test]
    fn build_report_owned_sorts_identically_to_build_report() {
        use crate::reports::outcomes::{CheckedOutcome, Outcome};
        use crate::reports::report::{build_report, build_report_owned};

        let mut outcomes = FxHashMap::default();
        outcomes.insert(
            "b.rs".into(),
            Outcome::checked(CheckedOutcome::new(vec![
                Finding::code("b.rs", 9, "STR-2", Severity::Warning, "late"),
                Finding::code("b.rs", 1, "STR-1", Severity::Error, "early"),
                Finding::code("b.rs", 1, "STR-1", Severity::Error, "tie"),
            ])),
        );
        outcomes.insert("a.rs".into(), Outcome::checked(CheckedOutcome::new(Vec::new())));
        outcomes.insert("c.bin".into(), Outcome::Unsupported("binary".into()));
        outcomes.insert("d.rs".into(), Outcome::Skipped("generated".into()));
        let path_findings = vec![Finding::code("b.rs", 1, "STR-1", Severity::Error, "path")];
        let borrowed = build_report(&outcomes, path_findings.clone(), vec!["m.rs".into()]);
        let owned = build_report_owned(outcomes, path_findings, vec!["m.rs".into()]);
        assert_eq!(owned, borrowed);
        assert_eq!(owned.checked_files, 2);
        assert_eq!(owned.findings[0].message, "early");
        assert_eq!(owned.findings[1].message, "tie");
        assert_eq!(owned.findings[2].message, "path");
        assert_eq!(owned.findings[3].message, "late");
    }
}
