use std::collections::BTreeMap;

use serde::ser::{SerializeMap as _, SerializeSeq as _};
use serde::{Serialize, Serializer};

use crate::cli::rendering::format::SnippetCache;
use crate::reports::findings::{Finding, FindingKind};
use crate::reports::report::{Report, ordered_checks};
use crate::reports::triage::{RankedGroups, TriageSlice};

struct OrderedCounts(Vec<(String, usize)>);

impl Serialize for OrderedCounts {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for (check_id, count) in &self.0 {
            map.serialize_entry(check_id, count)?;
        }
        map.end()
    }
}

#[derive(Serialize)]
struct JsonSummary {
    errors: usize,
    warnings: usize,
    checked_files: usize,
    unchecked_files: usize,
    skipped_files: usize,
    missing_paths: usize,
    unsupported_files: usize,
    verification_failures: usize,
    by_check: OrderedCounts,
    omitted: usize,
}

#[derive(Serialize)]
struct JsonFinding<'a> {
    path: &'a str,
    line: usize,
    check_id: &'a str,
    severity: &'a str,
    message: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    kind: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    snippet: Option<String>,
}

struct StreamFindings<'a> {
    ranked: &'a RankedGroups<'a>,
    stop: usize,
    context: bool,
}

impl Serialize for StreamFindings<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut seq = serializer.serialize_seq(Some(self.stop))?;
        let mut snippets = self.context.then(SnippetCache::default);
        let mut remaining = self.stop;
        for slice in &self.ranked.slices {
            if remaining == 0 {
                break;
            }
            let take = (slice.end - slice.start).min(remaining);
            remaining -= take;
            for finding in &self.ranked.backing[slice.start..slice.start + take] {
                seq.serialize_element(&json_finding(finding, &mut snippets))?;
            }
        }
        seq.end()
    }
}

#[derive(Serialize)]
struct JsonTriage<'a> {
    path: &'a str,
    distinct_checks: usize,
    findings: usize,
    fix: &'a BTreeMap<String, usize>,
    verify: &'a BTreeMap<String, usize>,
}

struct StreamTriage<'a>(&'a [TriageSlice]);

impl Serialize for StreamTriage<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut seq = serializer.serialize_seq(Some(self.0.len()))?;
        for slice in self.0 {
            seq.serialize_element(&JsonTriage {
                path: &slice.path,
                distinct_checks: slice.fix_counts.len(),
                findings: slice.end - slice.start,
                fix: &slice.fix_counts,
                verify: &slice.verify_counts,
            })?;
        }
        seq.end()
    }
}

#[derive(Serialize)]
struct JsonReason<'a> {
    path: &'a str,
    reason: &'a str,
}

struct StreamReasons<'a>(&'a BTreeMap<String, String>);

impl Serialize for StreamReasons<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut seq = serializer.serialize_seq(Some(self.0.len()))?;
        for (path, reason) in self.0 {
            seq.serialize_element(&JsonReason { path, reason })?;
        }
        seq.end()
    }
}

struct StreamKeys<'a>(&'a BTreeMap<String, String>);

impl Serialize for StreamKeys<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut seq = serializer.serialize_seq(Some(self.0.len()))?;
        for path in self.0.keys() {
            seq.serialize_element(path.as_str())?;
        }
        seq.end()
    }
}

#[derive(Serialize)]
pub(crate) struct JsonDocument<'a> {
    verification_status: &'static str,
    summary: JsonSummary,
    findings: StreamFindings<'a>,
    triage: StreamTriage<'a>,
    unchecked: StreamReasons<'a>,
    skipped: StreamReasons<'a>,
    unsupported: StreamKeys<'a>,
    missing: &'a [String],
    next_step: &'static str,
}

fn json_summary(report: &Report, ranked: &RankedGroups<'_>, stop: usize, failures: usize) -> JsonSummary {
    JsonSummary {
        errors: ranked.errors,
        warnings: report.findings.len().saturating_sub(ranked.errors),
        checked_files: report.checked_files,
        unchecked_files: report.unchecked.len(),
        skipped_files: report.skipped.len(),
        missing_paths: report.missing.len(),
        unsupported_files: report.unsupported.len(),
        verification_failures: failures,
        by_check: OrderedCounts(ordered_checks(&ranked.counts)),
        omitted: report.findings.len().saturating_sub(stop),
    }
}

pub(crate) fn json_document<'a>(
    report: &'a Report,
    ranked: &'a RankedGroups<'a>,
    limit: Option<usize>,
    context: bool,
    next_step: &'static str,
) -> JsonDocument<'a> {
    let stop = limit.map_or(report.findings.len(), |max| max.min(report.findings.len()));
    let failures = report.unchecked_failures() + ranked.verification_findings;
    JsonDocument {
        verification_status: if failures > 0 { "incomplete" } else { "complete" },
        summary: json_summary(report, ranked, stop, failures),
        findings: StreamFindings { ranked, stop, context },
        triage: StreamTriage(&ranked.slices),
        unchecked: StreamReasons(&report.unchecked),
        skipped: StreamReasons(&report.skipped),
        unsupported: StreamKeys(&report.unsupported),
        missing: &report.missing,
        next_step,
    }
}

fn json_finding<'a>(finding: &'a Finding, snippets: &mut Option<SnippetCache>) -> JsonFinding<'a> {
    JsonFinding {
        path: &finding.path,
        line: finding.line,
        check_id: &finding.check_id,
        severity: finding.severity.as_str(),
        message: &finding.message,
        kind: (finding.kind != FindingKind::Code).then_some(finding.kind.as_str()),
        snippet: snippets.as_mut().and_then(|cache| cache.for_finding(finding)),
    }
}
