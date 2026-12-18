use std::collections::BTreeMap;

use serde::ser::SerializeMap as _;
use serde::{Serialize, Serializer};

use crate::cli::rendering::format::SnippetCache;
use crate::reports::findings::{Finding, FindingKind};
use crate::reports::report::{Report, ordered_checks};
use crate::reports::triage::RankedGroups;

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

#[derive(Serialize)]
struct JsonTriage<'a> {
    path: &'a str,
    distinct_checks: usize,
    findings: usize,
    fix: &'a BTreeMap<String, usize>,
    verify: &'a BTreeMap<String, usize>,
}

#[derive(Serialize)]
struct JsonReason<'a> {
    path: &'a str,
    reason: &'a str,
}

#[derive(Serialize)]
pub(crate) struct JsonDocument<'a> {
    verification_status: &'static str,
    summary: JsonSummary,
    findings: Vec<JsonFinding<'a>>,
    triage: Vec<JsonTriage<'a>>,
    unchecked: Vec<JsonReason<'a>>,
    skipped: Vec<JsonReason<'a>>,
    unsupported: Vec<&'a str>,
    missing: &'a [String],
    next_step: &'static str,
}

pub(crate) fn json_document<'a>(
    report: &'a Report,
    ranked: &'a RankedGroups,
    limit: Option<usize>,
    context: bool,
    next_step: &'static str,
) -> JsonDocument<'a> {
    let stop = limit.map_or(report.findings.len(), |max| max.min(report.findings.len()));
    JsonDocument {
        verification_status: if verification_failures(report, ranked) > 0 {
            "incomplete"
        } else {
            "complete"
        },
        summary: json_summary(report, ranked, stop),
        findings: json_findings(ranked, stop, context),
        triage: ranked.slices.iter().map(json_triage).collect(),
        unchecked: json_reasons(&report.unchecked),
        skipped: json_reasons(&report.skipped),
        unsupported: report.unsupported.keys().map(String::as_str).collect(),
        missing: &report.missing,
        next_step,
    }
}

fn verification_failures(report: &Report, ranked: &RankedGroups) -> usize {
    report.unchecked_failures() + ranked.verification_findings
}

fn json_summary(report: &Report, ranked: &RankedGroups, stop: usize) -> JsonSummary {
    JsonSummary {
        errors: ranked.errors,
        warnings: report.findings.len().saturating_sub(ranked.errors),
        checked_files: report.checked_files,
        unchecked_files: report.unchecked.len(),
        skipped_files: report.skipped.len(),
        missing_paths: report.missing.len(),
        unsupported_files: report.unsupported.len(),
        verification_failures: verification_failures(report, ranked),
        by_check: OrderedCounts(ordered_checks(&ranked.counts)),
        omitted: report.findings.len().saturating_sub(stop),
    }
}

fn json_findings<'a>(ranked: &'a RankedGroups, stop: usize, context: bool) -> Vec<JsonFinding<'a>> {
    let mut snippets = context.then(SnippetCache::default);
    let mut findings = Vec::with_capacity(stop);
    let mut remaining = stop;
    for slice in &ranked.slices {
        if remaining == 0 {
            break;
        }
        let take = (slice.end - slice.start).min(remaining);
        remaining -= take;
        let shown = &ranked.backing[slice.start..slice.start + take];
        findings.extend(shown.iter().map(|finding| json_finding(finding, &mut snippets)));
    }
    findings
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

fn json_triage(slice: &crate::reports::triage::TriageSlice) -> JsonTriage<'_> {
    JsonTriage {
        path: &slice.path,
        distinct_checks: slice.fix_counts.len(),
        findings: slice.end - slice.start,
        fix: &slice.fix_counts,
        verify: &slice.verify_counts,
    }
}

fn json_reasons(reasons: &BTreeMap<String, String>) -> Vec<JsonReason<'_>> {
    reasons
        .iter()
        .map(|(path, reason)| JsonReason { path, reason })
        .collect()
}
