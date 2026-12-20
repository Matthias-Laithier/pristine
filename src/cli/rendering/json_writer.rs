use rayon::prelude::*;

use super::NEXT_STEP;
use super::format::SnippetCache;
use super::json_encode::{
    FINDINGS_CHUNK_SIZE, JsonParts, push_chunk_range, push_num_field, push_str_field, write_array, write_counts,
    write_reason, write_str_item,
};
use crate::reports::findings::{Finding, FindingKind};
use crate::reports::report::{Report, ordered_checks};
use crate::reports::triage::{RankedGroups, TriageSlice};

fn write_summary(out: &mut Vec<u8>, report: &Report, ranked: &RankedGroups<'_>, stop: usize, failures: usize) {
    let by_check = ordered_checks(&ranked.counts);
    push_num_field(out, b"  \"summary\": {\n    \"errors\": ", ranked.errors);
    push_num_field(
        out,
        b",\n    \"warnings\": ",
        report.findings.len().saturating_sub(ranked.errors),
    );
    push_num_field(out, b",\n    \"checked_files\": ", report.checked_files);
    push_num_field(out, b",\n    \"unchecked_files\": ", report.unchecked.len());
    push_num_field(out, b",\n    \"skipped_files\": ", report.skipped.len());
    push_num_field(out, b",\n    \"missing_paths\": ", report.missing.len());
    push_num_field(out, b",\n    \"unsupported_files\": ", report.unsupported.len());
    push_num_field(out, b",\n    \"verification_failures\": ", failures);
    write_counts(
        out,
        b",\n    \"by_check\": ",
        by_check.iter().map(|(id, n)| (id.as_str(), *n)),
        b"      ",
        b"    ",
    );
    push_num_field(out, b",\n    \"omitted\": ", report.findings.len().saturating_sub(stop));
    out.extend_from_slice(b"\n  },\n");
}

fn write_finding(out: &mut Vec<u8>, finding: &Finding, snippets: &mut Option<SnippetCache>) {
    push_str_field(out, b"    {\n      \"path\": ", &finding.path);
    push_num_field(out, b",\n      \"line\": ", finding.line);
    push_str_field(out, b",\n      \"check_id\": ", &finding.check_id);
    push_str_field(out, b",\n      \"severity\": ", finding.severity.as_str());
    push_str_field(out, b",\n      \"message\": ", &finding.message);
    if finding.kind != FindingKind::Code {
        push_str_field(out, b",\n      \"kind\": ", finding.kind.as_str());
    }
    if let Some(snippet) = snippets.as_mut().and_then(|cache| cache.for_finding(finding)) {
        push_str_field(out, b",\n      \"snippet\": ", &snippet);
    }
    out.extend_from_slice(b"\n    }");
}

pub(crate) fn write_findings(out: &mut Vec<u8>, ranked: &RankedGroups<'_>, stop: usize, context: bool) {
    if stop == 0 {
        out.extend_from_slice(b"  \"findings\": [],\n");
        return;
    }
    out.extend_from_slice(b"  \"findings\": [\n");
    let mut snippets = context.then(SnippetCache::default);
    let mut remaining = stop;
    let mut first = true;
    for slice in &ranked.slices {
        if remaining == 0 {
            break;
        }
        let take = (slice.end - slice.start).min(remaining);
        remaining -= take;
        let items = &ranked.backing[slice.start..slice.start + take];
        write_finding_slice(out, items, &mut snippets, &mut first);
    }
    out.extend_from_slice(b"\n  ],\n");
}

fn write_finding_slice(out: &mut Vec<u8>, findings: &[Finding], snippets: &mut Option<SnippetCache>, first: &mut bool) {
    for finding in findings {
        if !*first {
            out.extend_from_slice(b",\n");
        }
        *first = false;
        write_finding(out, finding, snippets);
    }
}

fn write_triage_slice(out: &mut Vec<u8>, slice: &TriageSlice) {
    push_str_field(out, b"    {\n      \"path\": ", &slice.path);
    push_num_field(out, b",\n      \"distinct_checks\": ", slice.fix_counts.len());
    push_num_field(out, b",\n      \"findings\": ", slice.end - slice.start);
    write_counts(
        out,
        b",\n      \"fix\": ",
        slice.fix_counts.iter().map(|(id, n)| (id.as_str(), *n)),
        b"        ",
        b"      ",
    );
    write_counts(
        out,
        b",\n      \"verify\": ",
        slice.verify_counts.iter().map(|(id, n)| (id.as_str(), *n)),
        b"        ",
        b"      ",
    );
    out.extend_from_slice(b"\n    }");
}

fn write_scope_sections(out: &mut Vec<u8>, report: &Report) {
    write_array(out, b"unchecked", report.unchecked.iter(), write_reason);
    write_array(out, b"skipped", report.skipped.iter(), write_reason);
    write_array(
        out,
        b"unsupported",
        report.unsupported.keys().map(String::as_str),
        write_str_item,
    );
    write_array(
        out,
        b"missing",
        report.missing.iter().map(String::as_str),
        write_str_item,
    );
}

fn build_finding_chunks(ranked: &RankedGroups<'_>, stop: usize) -> Vec<Vec<(usize, usize)>> {
    let mut chunks = Vec::with_capacity(stop.div_ceil(FINDINGS_CHUNK_SIZE));
    let mut current = Vec::new();
    let mut current_len = 0usize;
    let mut remaining = stop;
    for slice in &ranked.slices {
        if remaining == 0 {
            break;
        }
        let take = (slice.end - slice.start).min(remaining);
        remaining -= take;
        push_chunk_range(&mut chunks, &mut current, &mut current_len, (slice.start, take));
    }
    if !current.is_empty() {
        chunks.push(current);
    }
    chunks
}

fn render_finding_chunk(backing: &[Finding], ranges: &[(usize, usize)], chunk_index: usize) -> Vec<u8> {
    let count: usize = ranges.iter().map(|&(_, len)| len).sum();
    let mut out = Vec::with_capacity(count.saturating_mul(320).saturating_add(2));
    let mut first = chunk_index == 0;
    for &(start, len) in ranges {
        write_finding_slice(&mut out, &backing[start..start + len], &mut None, &mut first);
    }
    out
}

pub(crate) fn write_header(out: &mut Vec<u8>, report: &Report, ranked: &RankedGroups<'_>, stop: usize) {
    let failures = report.unchecked_failures() + ranked.verification_findings;
    let status = if failures > 0 { "incomplete" } else { "complete" };
    push_str_field(out, b"{\n  \"verification_status\": ", status);
    out.extend_from_slice(b",\n");
    write_summary(out, report, ranked, stop, failures);
}

pub(crate) fn write_footer(out: &mut Vec<u8>, report: &Report, ranked: &RankedGroups<'_>) {
    write_array(out, b"triage", ranked.slices.iter(), write_triage_slice);
    write_scope_sections(out, report);
    push_str_field(out, b"  \"next_step\": ", NEXT_STEP);
    out.extend_from_slice(b"\n}");
}

fn render_chunks(backing: &[Finding], ranges: &[Vec<(usize, usize)>]) -> Vec<Vec<u8>> {
    ranges
        .par_iter()
        .enumerate()
        .map(|(idx, chunk)| render_finding_chunk(backing, chunk, idx))
        .collect()
}

pub(crate) fn build_parallel_json_parts(
    report: &Report,
    ranked: &RankedGroups<'_>,
    stop: usize,
    footer_cap: usize,
) -> JsonParts {
    let mut header = Vec::with_capacity(2048);
    write_header(&mut header, report, ranked, stop);
    header.extend_from_slice(b"  \"findings\": [\n");
    let ranges = build_finding_chunks(ranked, stop);
    let (finding_chunks, footer) = rayon::join(
        || render_chunks(&ranked.backing, &ranges),
        || {
            let mut footer = Vec::with_capacity(footer_cap);
            footer.extend_from_slice(b"\n  ],\n");
            write_footer(&mut footer, report, ranked);
            footer
        },
    );
    JsonParts {
        header,
        finding_chunks,
        footer,
    }
}
