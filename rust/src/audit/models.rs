use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DependencyFinding {
    pub source_path: String,
    pub source_type: String,
    pub package: String,
    pub version: String,
    pub ecosystem: String,
    pub advisory_id: String,
    pub aliases: Vec<String>,
    pub fixed_versions: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceEvidence {
    pub path: String,
    pub source_type: String,
    pub package_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditReport {
    pub findings: Vec<DependencyFinding>,
    pub sources: Vec<SourceEvidence>,
    pub problems: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditCounts {
    pub advisory_records: usize,
    pub packages: usize,
    pub sources: usize,
    pub verification_failures: usize,
}

impl AuditReport {
    pub fn new(findings: Vec<DependencyFinding>, sources: Vec<SourceEvidence>, problems: Vec<String>) -> Self {
        Self {
            findings,
            sources,
            problems,
        }
    }

    pub fn verification_failed(&self) -> bool {
        !self.problems.is_empty() || !self.sources.iter().any(|source| source.package_count > 0)
    }

    pub fn counts(&self) -> AuditCounts {
        let failed = usize::from(self.verification_failed());
        AuditCounts {
            advisory_records: self.findings.len(),
            packages: self.sources.iter().map(|source| source.package_count).sum(),
            sources: self.sources.len(),
            verification_failures: self.problems.len().max(failed),
        }
    }
}
