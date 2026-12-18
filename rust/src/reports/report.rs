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
        let counts: FxHashMap<String, usize> = counts
            .into_iter()
            .map(|(check_id, count)| (check_id.to_string(), count))
            .collect();
        ReportTotals {
            errors,
            warnings: self.findings.len() - errors,
            verification_failures: verification,
            by_check: ordered_checks(&counts),
        }
    }
}

pub fn ordered_checks(counts: &FxHashMap<String, usize>) -> Vec<(String, usize)> {
    let mut items: Vec<(String, usize)> = counts.iter().map(|(id, count)| (id.clone(), *count)).collect();
    items.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    items
}

fn finding_order(left: &Finding, right: &Finding) -> Ordering {
    left.path
        .cmp(&right.path)
        .then_with(|| left.line.cmp(&right.line))
        .then_with(|| left.check_id.cmp(&right.check_id))
}

#[derive(Default)]
struct OutcomeBuckets {
    findings: Vec<Finding>,
    unchecked: BTreeMap<String, String>,
    unsupported: BTreeMap<String, String>,
    skipped: BTreeMap<String, String>,
}

fn absorb_outcome(buckets: &mut OutcomeBuckets, path: &str, outcome: &Outcome) {
    match outcome {
        Outcome::Checked(checked) => buckets.findings.extend(checked.findings.iter().cloned()),
        Outcome::Unsupported(reason) => {
            buckets.unchecked.insert(path.to_string(), reason.clone());
            buckets.unsupported.insert(path.to_string(), reason.clone());
        }
        Outcome::Unchecked(reason) => {
            buckets.unchecked.insert(path.to_string(), reason.clone());
        }
        Outcome::Skipped(reason) => {
            buckets.skipped.insert(path.to_string(), reason.clone());
        }
    }
}

fn outcome_buckets(outcomes: &FxHashMap<String, Outcome>) -> OutcomeBuckets {
    let capacity = outcomes
        .values()
        .map(|outcome| match outcome {
            Outcome::Checked(checked) => checked.findings.len(),
            _ => 0,
        })
        .sum();
    let mut buckets = OutcomeBuckets {
        findings: Vec::with_capacity(capacity),
        ..OutcomeBuckets::default()
    };
    for (path, outcome) in outcomes {
        absorb_outcome(&mut buckets, path, outcome);
    }
    buckets
}

fn sort_findings(findings: &mut [Finding]) {
    if findings.len() >= PARALLEL_SORT_MINIMUM {
        findings.par_sort_by(finding_order);
    } else {
        findings.sort_by(finding_order);
    }
}

pub fn build_report(
    outcomes: &FxHashMap<String, Outcome>,
    path_findings: Vec<Finding>,
    missing: Vec<String>,
) -> Report {
    let mut buckets = outcome_buckets(outcomes);
    let mut findings = Vec::with_capacity(buckets.findings.len() + path_findings.len());
    findings.append(&mut buckets.findings);
    findings.extend(path_findings);
    sort_findings(&mut findings);

    let checked_files = outcomes
        .len()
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
