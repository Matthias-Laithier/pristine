use std::fs;

use serde::{Deserialize, Serialize};

use crate::files::paths::FileStat;
use crate::reports::findings::Finding;
use crate::reports::outcomes::{CheckedOutcome, Outcome};

pub(super) use super::facts::record_facts;
pub use super::facts::{CheckedFacts, FactsMap};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatSignature {
    pub dev: u64,
    pub ino: u64,
    pub size: u64,
    pub mtime_ns: i128,
    pub ctime_ns: i128,
}

impl StatSignature {
    pub(super) fn from_metadata(metadata: &fs::Metadata) -> Self {
        Self::from_file_stat(&FileStat::from_metadata(metadata))
    }

    pub(super) fn from_file_stat(stat: &FileStat) -> Self {
        let (dev, ino, size, mtime_ns, ctime_ns) = stat.signature();
        Self {
            dev,
            ino,
            size,
            mtime_ns,
            ctime_ns,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CacheKey {
    pub path: String,
    pub contract_hash: [u8; 32],
    pub signature: StatSignature,
    pub content_hash: [u8; 32],
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CacheEntry {
    pub key: CacheKey,
    pub light: LightOutcome,
    pub recorded_ns: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum LightOutcome {
    Checked(Vec<Finding>),
    Unchecked(String),
    Unsupported(String),
    Skipped(String),
}

impl LightOutcome {
    pub(super) fn restore(&self, facts: Option<&CheckedFacts>) -> Outcome {
        match self {
            Self::Checked(findings) => {
                let mut checked = CheckedOutcome::new(findings.clone());
                if let Some(facts) = facts {
                    facts.apply(&mut checked);
                }
                Outcome::checked(checked)
            }
            Self::Unchecked(reason) => Outcome::Unchecked(reason.clone()),
            Self::Unsupported(reason) => Outcome::Unsupported(reason.clone()),
            Self::Skipped(reason) => Outcome::Skipped(reason.clone()),
        }
    }

    pub(super) fn into_outcome(self, facts: Option<CheckedFacts>) -> Outcome {
        match self {
            Self::Checked(findings) => {
                let mut checked = CheckedOutcome::new(findings);
                if let Some(facts) = facts {
                    facts.apply_owned(&mut checked);
                }
                Outcome::checked(checked)
            }
            Self::Unchecked(reason) => Outcome::Unchecked(reason),
            Self::Unsupported(reason) => Outcome::Unsupported(reason),
            Self::Skipped(reason) => Outcome::Skipped(reason),
        }
    }
}

pub(super) fn split(outcome: Outcome) -> (LightOutcome, Option<CheckedFacts>) {
    match outcome {
        Outcome::Checked(mut checked) => {
            let findings = std::mem::take(&mut checked.findings);
            let facts = CheckedFacts::take(&mut checked);
            (LightOutcome::Checked(findings), Some(facts))
        }
        Outcome::Unchecked(reason) => (LightOutcome::Unchecked(reason), None),
        Outcome::Unsupported(reason) => (LightOutcome::Unsupported(reason), None),
        Outcome::Skipped(reason) => (LightOutcome::Skipped(reason), None),
    }
}

pub(super) fn split_ref(outcome: &Outcome) -> (LightOutcome, Option<CheckedFacts>) {
    match outcome {
        Outcome::Checked(checked) => (
            LightOutcome::Checked(checked.findings.clone()),
            Some(CheckedFacts::from_checked_ref(checked)),
        ),
        Outcome::Unchecked(reason) => (LightOutcome::Unchecked(reason.clone()), None),
        Outcome::Unsupported(reason) => (LightOutcome::Unsupported(reason.clone()), None),
        Outcome::Skipped(reason) => (LightOutcome::Skipped(reason.clone()), None),
    }
}
