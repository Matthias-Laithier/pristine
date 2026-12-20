use std::cmp::Ordering;
use std::collections::BTreeMap;

use rayon::prelude::ParallelSliceMut;
use rustc_hash::FxHashMap;

use crate::reports::findings::{Finding, FindingKind, Severity};
use crate::reports::outcomes::Outcome;

const PARALLEL_SORT_MINIMUM: usize = 4096;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReportTotals {
    pub errors: usize,
    pub warnings: usize,
    pub verification_failures: usize,
    pub by_check: Vec<(String, usize)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub findings: Vec<Finding>,
    pub unchecked: BTreeMap<String, String>,
    pub skipped: BTreeMap<String, String>,
    pub checked_files: usize,
    pub missing: Vec<String>,
    pub unsupported: BTreeMap<String, String>,
}

impl Report {
    pub fn empty() -> Self {
        Self {
            findings: Vec::new(),
            unchecked: BTreeMap::new(),
            skipped: BTreeMap::new(),
            checked_files: 0,
            missing: Vec::new(),
            unsupported: BTreeMap::new(),
        }
    }

    pub fn count(&self, severity: Severity) -> usize {
        self.findings.iter().filter(|f| f.severity == severity).count()
    }

    pub fn unchecked_failures(&self) -> usize {
        self.unchecked.len().saturating_sub(self.unsupported.len())
    }

    pub fn verification_failures(&self) -> usize {
        let ver_findings = self
            .findings
            .iter()
            .filter(|f| f.kind == FindingKind::Verification)
            .count();
        self.unchecked_failures() + ver_findings
    }

    pub fn verification_failed(&self) -> bool {
        if self.unchecked_failures() > 0 {
            return true;
        }
        self.findings.iter().any(|f| f.kind == FindingKind::Verification)
    }

    pub fn totals(&self) -> ReportTotals {
        let mut errors = 0usize;
        let mut verification = self.unchecked_failures();
        let mut counts: FxHashMap<&str, usize> = FxHashMap::default();
        for f in &self.findings {
            if f.severity == Severity::Error {
                errors += 1;
            }
            if f.kind == FindingKind::Verification {
                verification += 1;
            }
            *counts.entry(f.check_id.as_str()).or_insert(0) += 1;
        }
        let mut by_check: Vec<(String, usize)> = counts
            .into_iter()
            .map(|(check_id, count)| (check_id.to_string(), count))
            .collect();
        by_check.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        ReportTotals {
            errors,
            warnings: self.findings.len() - errors,
            verification_failures: verification,
            by_check,
        }
    }
}

pub fn ordered_checks(counts: &FxHashMap<String, usize>) -> Vec<(String, usize)> {
    let mut items: Vec<(String, usize)> = counts.iter().map(|(id, count)| (id.clone(), *count)).collect();
    items.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    items
}

fn finding_order(left: &Finding, right: &Finding) -> Ordering {
    (&left.path, left.line, &left.check_id).cmp(&(&right.path, right.line, &right.check_id))
}

fn line_order(left: &Finding, right: &Finding) -> Ordering {
    (left.line, &left.check_id).cmp(&(right.line, &right.check_id))
}

#[derive(Default)]
struct OutcomeBuckets {
    groups: Vec<(String, Vec<Finding>)>,
    finding_count: usize,
    unchecked: BTreeMap<String, String>,
    unsupported: BTreeMap<String, String>,
    skipped: BTreeMap<String, String>,
}

fn absorb_outcome(buckets: &mut OutcomeBuckets, path: String, outcome: Outcome) {
    match outcome {
        Outcome::Checked(checked) if !checked.findings.is_empty() => {
            buckets.finding_count += checked.findings.len();
            buckets.groups.push((path, checked.findings));
        }
        Outcome::Checked(_) => {}
        Outcome::Unsupported(reason) => {
            buckets.unchecked.insert(path.clone(), reason.clone());
            buckets.unsupported.insert(path, reason);
        }
        Outcome::Unchecked(reason) => {
            buckets.unchecked.insert(path, reason);
        }
        Outcome::Skipped(reason) => {
            buckets.skipped.insert(path, reason);
        }
    }
}

fn collect_findings(
    mut groups: Vec<(String, Vec<Finding>)>,
    group_findings: usize,
    path_findings: Vec<Finding>,
) -> Vec<Finding> {
    groups.sort_by(|left, right| left.0.cmp(&right.0));
    let mut findings = Vec::with_capacity(group_findings + path_findings.len());
    let mut aligned = true;
    for (path, mut group) in groups {
        let same_path = group.iter().all(|finding| finding.path == path);
        aligned &= same_path;
        if same_path && group.len() > 1 {
            group.sort_by(line_order);
        }
        findings.extend(group);
    }
    let extra = path_findings.len();
    findings.extend(path_findings);
    if aligned && extra == 0 {
        return findings;
    }
    if (!aligned || extra >= PARALLEL_SORT_MINIMUM) && findings.len() >= PARALLEL_SORT_MINIMUM {
        findings.par_sort_by(finding_order);
    } else {
        findings.sort_by(finding_order);
    }
    findings
}

pub fn build_report(
    outcomes: &FxHashMap<String, Outcome>,
    path_findings: Vec<Finding>,
    missing: Vec<String>,
) -> Report {
    build_report_owned(outcomes.clone(), path_findings, missing)
}

pub fn build_report_owned(
    outcomes: FxHashMap<String, Outcome>,
    path_findings: Vec<Finding>,
    missing: Vec<String>,
) -> Report {
    let total_outcomes = outcomes.len();
    let mut buckets = OutcomeBuckets {
        groups: Vec::with_capacity(total_outcomes),
        ..OutcomeBuckets::default()
    };
    for (path, outcome) in outcomes {
        absorb_outcome(&mut buckets, path, outcome);
    }
    let findings = collect_findings(buckets.groups, buckets.finding_count, path_findings);
    let checked_files = total_outcomes
        .saturating_sub(buckets.unchecked.len())
        .saturating_sub(buckets.skipped.len());
    Report {
        findings,
        unchecked: buckets.unchecked,
        skipped: buckets.skipped,
        checked_files,
        missing,
        unsupported: buckets.unsupported,
    }
}
