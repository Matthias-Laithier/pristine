use std::collections::BTreeMap;

use rustc_hash::FxHashMap;

use crate::reports::findings::{Finding, FindingKind, Severity};
use crate::reports::outcomes::Outcome;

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
        let mut counts: FxHashMap<String, usize> = FxHashMap::default();
        for f in &self.findings {
            if f.severity == Severity::Error {
                errors += 1;
            }
            if f.kind == FindingKind::Verification {
                verification += 1;
            }
            *counts.entry(f.check_id.clone()).or_insert(0) += 1;
        }
        ReportTotals {
            errors,
            warnings: self.findings.len() - errors,
            verification_failures: verification,
            by_check: ordered_checks(counts),
        }
    }
}

pub fn ordered_checks(counts: FxHashMap<String, usize>) -> Vec<(String, usize)> {
    let mut items: Vec<(String, usize)> = counts.into_iter().collect();
    items.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    items
}

pub fn build_report(
    outcomes: &FxHashMap<String, Outcome>,
    path_findings: Vec<Finding>,
    missing: Vec<String>,
) -> Report {
    let mut by_path: BTreeMap<String, Vec<Finding>> = BTreeMap::new();
    let mut unchecked: BTreeMap<String, String> = BTreeMap::new();
    let mut unsupported: BTreeMap<String, String> = BTreeMap::new();
    let mut skipped: BTreeMap<String, String> = BTreeMap::new();

    for (path, outcome) in outcomes {
        match outcome {
            Outcome::Checked(checked) => {
                for f in &checked.findings {
                    by_path.entry(f.path.clone()).or_default().push(f.clone());
                }
            }
            Outcome::Unsupported(reason) => {
                unchecked.insert(path.clone(), reason.clone());
                unsupported.insert(path.clone(), reason.clone());
            }
            Outcome::Unchecked(reason) => {
                unchecked.insert(path.clone(), reason.clone());
            }
            Outcome::Skipped(reason) => {
                skipped.insert(path.clone(), reason.clone());
            }
        }
    }

    for f in path_findings {
        by_path.entry(f.path.clone()).or_default().push(f);
    }

    let mut findings = Vec::new();
    for (_path, mut bucket) in by_path {
        bucket.sort_by(|a, b| a.line.cmp(&b.line).then_with(|| a.check_id.cmp(&b.check_id)));
        findings.extend(bucket);
    }

    let checked_files = outcomes
        .len()
        .saturating_sub(unchecked.len())
        .saturating_sub(skipped.len());

    Report {
        findings,
        unchecked,
        skipped,
        checked_files,
        missing,
        unsupported,
    }
}
