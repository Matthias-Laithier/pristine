use std::collections::BTreeMap;

use rustc_hash::FxHashMap;

use crate::cli::rendering::format::{SnippetCache, counted, location, verification_prefix};
use crate::cli::rendering::format::{scope_lines, skipped_lines, summary_lines};
use crate::reports::findings::Finding;
use crate::reports::report::{Report, ReportTotals, ordered_checks};
use crate::reports::triage::{DependencyEdge, RankedGroups, TriageSlice, ranked_groups};

const MAX_OMITTED_OVERVIEWS: usize = 20;

struct Shown {
    counts: FxHashMap<String, usize>,
    omitted_overviews: usize,
    snippets: Option<SnippetCache>,
    tracking_omitted: bool,
}

pub fn render_text(
    report: &Report,
    limit: Option<usize>,
    context: bool,
    triage_order: &str,
    edges: Option<&[DependencyEdge]>,
) -> String {
    let ranked = ranked_groups(&report.findings, edges, triage_order);
    let totals = ReportTotals {
        errors: ranked.errors,
        warnings: report.findings.len().saturating_sub(ranked.errors),
        verification_failures: report.unchecked_failures() + ranked.verification_findings,
        by_check: ordered_checks(&ranked.counts),
    };
    let mut lines = findings_lines(&ranked, limit, context, triage_order, &totals);
    lines.extend(scope_lines(report));
    lines.extend(skipped_lines(report));
    if !lines.is_empty() {
        lines.push(String::new());
    }
    lines.extend(summary_lines(report, &totals));
    lines.join("\n")
}

fn findings_lines(
    ranked: &RankedGroups,
    limit: Option<usize>,
    context: bool,
    triage_order: &str,
    totals: &ReportTotals,
) -> Vec<String> {
    if ranked.slices.is_empty() {
        return Vec::new();
    }
    let mut lines = vec![format!("Findings (ranked by {})", ranked_label(triage_order))];
    let mut remaining = limit.unwrap_or(ranked.backing.len());
    let tracking_omitted = remaining < ranked.backing.len();
    let mut shown = Shown {
        counts: FxHashMap::default(),
        omitted_overviews: 0,
        snippets: context.then(SnippetCache::default),
        tracking_omitted,
    };
    for slice in &ranked.slices {
        slice_lines(slice, ranked, &mut remaining, &mut shown, &mut lines);
    }
    if tracking_omitted {
        lines.extend(omitted_lines(&shown, totals));
    }
    lines
}

fn ranked_label(triage_order: &str) -> &'static str {
    if triage_order == "topo" {
        "dependency layer, then fan-in"
    } else {
        "distinct code checks, then path"
    }
}

fn slice_lines(
    slice: &TriageSlice,
    ranked: &RankedGroups,
    remaining: &mut usize,
    shown: &mut Shown,
    lines: &mut Vec<String>,
) {
    if *remaining == 0 {
        shown.omitted_overviews += 1;
        if shown.omitted_overviews <= MAX_OMITTED_OVERVIEWS {
            lines.push(String::new());
            lines.push(file_overview(slice));
        }
        return;
    }
    lines.push(String::new());
    lines.push(file_overview(slice));
    let take = (slice.end - slice.start).min(*remaining);
    *remaining -= take;
    for finding in &ranked.backing[slice.start..slice.start + take] {
        finding_lines(finding, shown, lines);
    }
}

fn finding_lines(finding: &Finding, shown: &mut Shown, lines: &mut Vec<String>) {
    lines.push(format!(
        "  - {}: {}{} {}: {}",
        location(finding),
        verification_prefix(finding),
        finding.check_id,
        finding.severity.as_str(),
        finding.message
    ));
    if let Some(snippets) = shown.snippets.as_mut()
        && let Some(snippet) = snippets.for_finding(finding)
    {
        lines.push(format!("      | {snippet}"));
    }
    if shown.tracking_omitted {
        *shown.counts.entry(finding.check_id.clone()).or_insert(0) += 1;
    }
}

fn file_overview(slice: &TriageSlice) -> String {
    let warnings = (slice.end - slice.start).saturating_sub(slice.errors);
    let mut parts: Vec<String> = Vec::new();
    if slice.errors > 0 {
        parts.push(counted(slice.errors, "error"));
    }
    if warnings > 0 {
        parts.push(counted(warnings, "warning"));
    }
    let mut out = format!("{}\n  {}", slice.path, parts.join(", "));
    for (prefix, counts) in [("fix", &slice.fix_counts), ("verify", &slice.verify_counts)] {
        if !counts.is_empty() {
            let keys = counts.keys().map(String::as_str).collect::<Vec<_>>().join(", ");
            out.push_str(&format!("; {prefix} {keys}"));
        }
    }
    out
}

fn omitted_lines(shown: &Shown, totals: &ReportTotals) -> Vec<String> {
    let mut omitted: BTreeMap<&str, usize> = BTreeMap::new();
    let mut total = 0usize;
    for (check_id, count) in &totals.by_check {
        let visible = shown.counts.get(check_id).copied().unwrap_or(0);
        if *count > visible {
            total += *count - visible;
            omitted.insert(check_id.as_str(), *count - visible);
        }
    }
    if total == 0 {
        return Vec::new();
    }
    let hidden = shown.omitted_overviews.saturating_sub(MAX_OMITTED_OVERVIEWS);
    let extra_files = if hidden > 0 {
        format!(" across {}", counted(hidden, "more file"))
    } else {
        String::new()
    };
    let checks: Vec<String> = omitted
        .into_iter()
        .map(|(check_id, count)| format!("{check_id} {count}"))
        .collect();
    vec![format!(
        "... {}{extra_files} omitted ({}); raise --max or remove --max to see them all",
        counted(total, "more finding"),
        checks.join(", ")
    )]
}
