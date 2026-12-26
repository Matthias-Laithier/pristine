use std::collections::BTreeMap;
use std::io::{self, Write};

use rustc_hash::FxHashMap;

use crate::cli::rendering::format::{
    SnippetCache, counted, location, scope_lines, skipped_lines, summary_lines, verification_prefix,
};
use crate::reports::findings::Finding;
use crate::reports::report::{Report, ReportTotals, ordered_checks};
use crate::reports::triage::{DependencyEdge, RankedGroups, TriageSlice, ranked_groups};

const MAX_OMITTED_OVERVIEWS: usize = 20;

struct Shown<'a> {
    counts: FxHashMap<&'a str, usize>,
    omitted_overviews: usize,
    snippets: Option<SnippetCache>,
    tracking_omitted: bool,
}

fn write_str_lines<W: Write>(out: &mut W, started: &mut bool, lines: &[String]) -> io::Result<()> {
    for text in lines {
        if *started {
            out.write_all(b"\n")?;
        }
        *started = true;
        out.write_all(text.as_bytes())?;
    }
    Ok(())
}

pub fn write_text<W: Write>(
    mut out: W,
    report: &Report,
    limit: Option<usize>,
    context: bool,
    triage_order: &str,
    edges: Option<&[DependencyEdge]>,
) -> io::Result<()> {
    let ranked = ranked_groups(&report.findings, edges, triage_order);
    let totals = ReportTotals {
        errors: ranked.errors,
        warnings: report.findings.len().saturating_sub(ranked.errors),
        verification_failures: report.unchecked_failures() + ranked.verification_findings,
        by_check: ordered_checks(&ranked.counts),
    };
    let mut started = !ranked.slices.is_empty();
    if started {
        write_findings(&ranked, limit, context, triage_order, &totals, &mut out)?;
    }
    write_str_lines(&mut out, &mut started, &scope_lines(report))?;
    write_str_lines(&mut out, &mut started, &skipped_lines(report))?;
    if started {
        out.write_all(b"\n")?;
    }
    write_str_lines(&mut out, &mut started, &summary_lines(report, &totals))
}

pub fn render_text(
    report: &Report,
    limit: Option<usize>,
    context: bool,
    triage_order: &str,
    edges: Option<&[DependencyEdge]>,
) -> String {
    let mut buffer = Vec::new();
    let _ = write_text(&mut buffer, report, limit, context, triage_order, edges);
    String::from_utf8(buffer).unwrap_or_else(|error| String::from_utf8_lossy(error.as_bytes()).into_owned())
}

fn write_findings<W: Write>(
    ranked: &RankedGroups<'_>,
    limit: Option<usize>,
    context: bool,
    triage_order: &str,
    totals: &ReportTotals,
    out: &mut W,
) -> io::Result<()> {
    let label = if triage_order == "topo" {
        "dependency layer, then fan-in"
    } else {
        "distinct code checks, then path"
    };
    write!(out, "Findings (ranked by {label})")?;
    let mut remaining = limit.unwrap_or(ranked.backing.len());
    let tracking_omitted = remaining < ranked.backing.len();
    let mut shown = Shown {
        counts: FxHashMap::default(),
        omitted_overviews: 0,
        snippets: context.then(SnippetCache::default),
        tracking_omitted,
    };
    for slice in &ranked.slices {
        write_slice(slice, ranked, &mut remaining, &mut shown, out)?;
    }
    if tracking_omitted {
        write_omitted(&shown, totals, out)?;
    }
    Ok(())
}

fn write_slice<'a, W: Write>(
    slice: &TriageSlice,
    ranked: &'a RankedGroups<'a>,
    remaining: &mut usize,
    shown: &mut Shown<'a>,
    out: &mut W,
) -> io::Result<()> {
    if *remaining == 0 {
        shown.omitted_overviews += 1;
        if shown.omitted_overviews <= MAX_OMITTED_OVERVIEWS {
            write_file_overview(slice, out)?;
        }
        return Ok(());
    }
    write_file_overview(slice, out)?;
    let take = (slice.end - slice.start).min(*remaining);
    *remaining -= take;
    for finding in &ranked.backing[slice.start..slice.start + take] {
        write_finding(finding, shown, out)?;
    }
    Ok(())
}

fn write_finding<'a, W: Write>(finding: &'a Finding, shown: &mut Shown<'a>, out: &mut W) -> io::Result<()> {
    write!(
        out,
        "\n  - {}: {}{} {}: {}",
        location(finding),
        verification_prefix(finding),
        finding.check_id,
        finding.severity.as_str(),
        finding.message
    )?;
    if let Some(snippets) = shown.snippets.as_mut()
        && let Some(snippet) = snippets.for_finding(finding)
    {
        write!(out, "\n      | {snippet}")?;
    }
    if shown.tracking_omitted {
        *shown.counts.entry(finding.check_id.as_str()).or_insert(0) += 1;
    }
    Ok(())
}

fn write_file_overview<W: Write>(slice: &TriageSlice, out: &mut W) -> io::Result<()> {
    let warnings = (slice.end - slice.start).saturating_sub(slice.errors);
    write!(out, "\n\n{}\n  ", slice.path)?;
    match (slice.errors, warnings) {
        (0, 0) => {}
        (0, w) => write!(out, "{}", counted(w, "warning"))?,
        (e, 0) => write!(out, "{}", counted(e, "error"))?,
        (e, w) => write!(out, "{}, {}", counted(e, "error"), counted(w, "warning"))?,
    }
    write_check_counts(out, "fix", &slice.fix_counts)?;
    write_check_counts(out, "verify", &slice.verify_counts)
}

fn write_check_counts<W: Write>(out: &mut W, prefix: &str, counts: &BTreeMap<String, usize>) -> io::Result<()> {
    let mut keys = counts.keys();
    let Some(first) = keys.next() else {
        return Ok(());
    };
    write!(out, "; {prefix} {first}")?;
    for key in keys {
        write!(out, ", {key}")?;
    }
    Ok(())
}

fn write_omitted<W: Write>(shown: &Shown<'_>, totals: &ReportTotals, out: &mut W) -> io::Result<()> {
    let mut omitted: BTreeMap<&str, usize> = BTreeMap::new();
    let mut total = 0usize;
    for (check_id, count) in &totals.by_check {
        let visible = shown.counts.get(check_id.as_str()).copied().unwrap_or(0);
        if *count > visible {
            total += *count - visible;
            omitted.insert(check_id.as_str(), *count - visible);
        }
    }
    if total == 0 {
        return Ok(());
    }
    let hidden = shown.omitted_overviews.saturating_sub(MAX_OMITTED_OVERVIEWS);
    let extra = if hidden > 0 {
        format!(" across {}", counted(hidden, "more file"))
    } else {
        String::new()
    };
    let checks: Vec<String> = omitted.into_iter().map(|(id, n)| format!("{id} {n}")).collect();
    write!(
        out,
        "\n... {}{extra} omitted ({}); raise --max or remove --max to see them all",
        counted(total, "more finding"),
        checks.join(", ")
    )
}
