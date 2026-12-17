use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;

use rustc_hash::FxHashMap;
use serde_json::{Map, Value, json};

use crate::reports::findings::{Finding, FindingKind};
use crate::reports::report::{Report, ReportTotals, ordered_checks};
use crate::reports::triage::{DependencyEdge, TriageSlice, ranked_groups};

pub const NEXT_STEP: &str = "Resolve errors and verification gaps. Warnings need judgment. A clean scan establishes only the patterns listed by pristine checks.";

const MAX_OMITTED_OVERVIEWS: usize = 20;
const TOP_UNSUPPORTED_EXTS: usize = 8;

fn is_file_level_check(cid: &str) -> bool {
    matches!(
        cid,
        "STR-1" | "STR-7" | "STR-9" | "STR-12" | "SAFE-12" | "PROJ-1"
    )
}

fn is_file_level_first_line_check(cid: &str) -> bool {
    matches!(cid, "PROJ-3" | "PROJ-4")
}

pub fn counted(count: usize, noun: &str) -> String {
    if count == 1 {
        format!("{count} {noun}")
    } else {
        format!("{count} {noun}s")
    }
}

struct SnippetCache {
    lines: FxHashMap<String, Vec<String>>,
}

impl SnippetCache {
    fn new() -> Self {
        Self {
            lines: FxHashMap::default(),
        }
    }

    fn for_finding(&mut self, finding: &Finding) -> Option<String> {
        let first = finding.line == 1
            && (finding.kind == FindingKind::Verification || is_file_level_first_line_check(&finding.check_id));
        if finding.line == 0 || is_file_level_check(&finding.check_id) || first {
            return None;
        }
        let lines = self.lines.entry(finding.path.clone()).or_insert_with(|| {
            std::fs::read(&finding.path)
                .map(|bytes| {
                    String::from_utf8_lossy(&bytes)
                        .lines()
                        .map(|l| l.to_string())
                        .collect()
                })
                .unwrap_or_default()
        });
        lines
            .get(finding.line - 1)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    }
}

pub fn render_json(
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
        by_check: ordered_checks(ranked.counts),
    };
    let stop = match limit {
        Some(n) => n.min(report.findings.len()),
        None => report.findings.len(),
    };
    let omitted = report.findings.len().saturating_sub(stop);
    let status = if totals.verification_failures > 0 {
        "incomplete"
    } else {
        "complete"
    };

    let mut by_check_map = Map::new();
    for (cid, count) in &totals.by_check {
        by_check_map.insert(cid.clone(), json!(count));
    }

    let mut snippets = if context { Some(SnippetCache::new()) } else { None };
    let mut findings_json = Vec::with_capacity(stop);
    let mut remaining = stop;
    for slice in &ranked.slices {
        if remaining == 0 {
            break;
        }
        let take = (slice.end - slice.start).min(remaining);
        remaining -= take;
        for f in &ranked.backing[slice.start..slice.start + take] {
            let mut obj = Map::new();
            obj.insert("path".into(), json!(f.path));
            obj.insert("line".into(), json!(f.line));
            obj.insert("check_id".into(), json!(f.check_id));
            obj.insert("severity".into(), json!(f.severity.as_str()));
            obj.insert("message".into(), json!(f.message));
            if f.kind != FindingKind::Code {
                obj.insert("kind".into(), json!(f.kind.as_str()));
            }
            if let Some(ref mut sc) = snippets {
                if let Some(snip) = sc.for_finding(f) {
                    obj.insert("snippet".into(), json!(snip));
                }
            }
            findings_json.push(Value::Object(obj));
        }
    }

    let triage_json: Vec<Value> = ranked
        .slices
        .iter()
        .map(|s| {
            let fix: Map<String, Value> = s.fix_counts.iter().map(|(k, v)| (k.clone(), json!(v))).collect();
            let verify: Map<String, Value> = s.verify_counts.iter().map(|(k, v)| (k.clone(), json!(v))).collect();
            json!({
                "path": s.path,
                "distinct_checks": s.fix_counts.len(),
                "findings": s.end - s.start,
                "fix": fix,
                "verify": verify,
            })
        })
        .collect();

    let unchecked_json: Vec<Value> = report
        .unchecked
        .iter()
        .map(|(p, r)| json!({ "path": p, "reason": r }))
        .collect();
    let skipped_json: Vec<Value> = report
        .skipped
        .iter()
        .map(|(p, r)| json!({ "path": p, "reason": r }))
        .collect();
    let unsupported_json: Vec<&String> = report.unsupported.keys().collect();

    let doc = json!({
        "verification_status": status,
        "summary": {
            "errors": totals.errors,
            "warnings": totals.warnings,
            "checked_files": report.checked_files,
            "unchecked_files": report.unchecked.len(),
            "skipped_files": report.skipped.len(),
            "missing_paths": report.missing.len(),
            "unsupported_files": report.unsupported.len(),
            "verification_failures": totals.verification_failures,
            "by_check": by_check_map,
            "omitted": omitted,
        },
        "findings": findings_json,
        "triage": triage_json,
        "unchecked": unchecked_json,
        "skipped": skipped_json,
        "unsupported": unsupported_json,
        "missing": report.missing,
        "next_step": NEXT_STEP,
    });

    serde_json::to_string_pretty(&doc).unwrap_or_else(|_| "{}".to_string())
}

fn file_overview(slice: &TriageSlice) -> String {
    let total = slice.end - slice.start;
    let warns = total.saturating_sub(slice.errors);
    let e_s = if slice.errors > 0 {
        format!(
            "{} {}",
            slice.errors,
            if slice.errors == 1 { "error" } else { "errors" }
        )
    } else {
        String::new()
    };
    let w_s = if warns > 0 {
        format!("{} {}", warns, if warns == 1 { "warning" } else { "warnings" })
    } else {
        String::new()
    };
    let sev = match (e_s.is_empty(), w_s.is_empty()) {
        (false, false) => format!("{e_s}, {w_s}"),
        (false, true) => e_s,
        _ => w_s,
    };
    let mut out = format!("{}\n  {sev}", slice.path);
    if !slice.fix_counts.is_empty() {
        let names: Vec<&str> = slice.fix_counts.keys().map(String::as_str).collect();
        let _ = write!(out, "; fix {}", names.join(", "));
    }
    if !slice.verify_counts.is_empty() {
        let names: Vec<&str> = slice.verify_counts.keys().map(String::as_str).collect();
        let _ = write!(out, "; verify {}", names.join(", "));
    }
    out
}

fn unsupported_lines(unsupported: &BTreeMap<String, String>) -> Vec<String> {
    if unsupported.is_empty() {
        return Vec::new();
    }
    let mut by_reason: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (p, r) in unsupported {
        by_reason.entry(r.as_str()).or_default().push(p.as_str());
    }
    let mut out = Vec::new();
    for (reason, paths) in by_reason {
        let mut exts: FxHashMap<String, usize> = FxHashMap::default();
        for p in &paths {
            let path = Path::new(p);
            let key = path
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| format!(".{}", e.to_ascii_lowercase()))
                .unwrap_or_else(|| {
                    path.file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or(p)
                        .to_string()
                });
            *exts.entry(key).or_insert(0) += 1;
        }
        let mut ranked: Vec<(String, usize)> = exts.into_iter().collect();
        ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        ranked.truncate(TOP_UNSUPPORTED_EXTS);
        let top: Vec<String> = ranked.into_iter().map(|(ext, n)| format!("{ext} {n}")).collect();
        let suffix = if top.is_empty() {
            String::new()
        } else {
            format!(" ({})", top.join(", "))
        };
        out.push(format!(
            "unsupported: {}, {reason}{suffix}",
            counted(paths.len(), "file")
        ));
    }
    out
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
        by_check: ordered_checks(ranked.counts),
    };

    let mut lines: Vec<String> = Vec::new();
    let mut snippets = if context { Some(SnippetCache::new()) } else { None };

    if !ranked.slices.is_empty() {
        let label = if triage_order == "topo" {
            "dependency layer, then fan-in"
        } else {
            "distinct code checks, then path"
        };
        lines.push(format!("Findings (ranked by {label})"));
        let mut remaining = limit.unwrap_or(ranked.backing.len());
        let tracking_omitted = remaining < ranked.backing.len();
        let mut shown: FxHashMap<String, usize> = FxHashMap::default();
        let mut omitted_overviews = 0usize;

        for slice in &ranked.slices {
            if remaining == 0 {
                omitted_overviews += 1;
                if omitted_overviews <= MAX_OMITTED_OVERVIEWS {
                    lines.push(String::new());
                    lines.push(file_overview(slice));
                }
                continue;
            }
            lines.push(String::new());
            lines.push(file_overview(slice));
            let take = (slice.end - slice.start).min(remaining);
            remaining -= take;
            for f in &ranked.backing[slice.start..slice.start + take] {
                let is_file = f.line == 0
                    || is_file_level_check(&f.check_id)
                    || (f.line == 1
                        && (f.kind == FindingKind::Verification
                            || is_file_level_first_line_check(&f.check_id)));
                let loc = if is_file {
                    "file".to_string()
                } else {
                    format!("line {}", f.line)
                };
                let verify_pfx = if f.kind == FindingKind::Verification {
                    "verify "
                } else {
                    ""
                };
                lines.push(format!(
                    "  - {loc}: {verify_pfx}{} {}: {}",
                    f.check_id,
                    f.severity.as_str(),
                    f.message
                ));
                if let Some(ref mut sc) = snippets {
                    if let Some(snip) = sc.for_finding(f) {
                        lines.push(format!("      | {snip}"));
                    }
                }
                if tracking_omitted {
                    *shown.entry(f.check_id.clone()).or_insert(0) += 1;
                }
            }
        }

        if tracking_omitted {
            let mut omitted_by_check: BTreeMap<&str, usize> = BTreeMap::new();
            let mut total_omitted = 0usize;
            for (cid, count) in &totals.by_check {
                let s = shown.get(cid).copied().unwrap_or(0);
                if *count > s {
                    let rem = *count - s;
                    total_omitted += rem;
                    omitted_by_check.insert(cid.as_str(), rem);
                }
            }
            if total_omitted > 0 {
                let more = counted(total_omitted, "more finding");
                let hidden = omitted_overviews.saturating_sub(MAX_OMITTED_OVERVIEWS);
                let extra_files = if hidden > 0 {
                    format!(" across {}", counted(hidden, "more file"))
                } else {
                    String::new()
                };
                let checks: Vec<String> = omitted_by_check
                    .into_iter()
                    .map(|(c, n)| format!("{c} {n}"))
                    .collect();
                lines.push(format!(
                    "... {more}{extra_files} omitted ({}); raise --max or remove --max to see them all",
                    checks.join(", ")
                ));
            }
        }
    }

    for p in &report.missing {
        lines.push(format!("missing: {p}"));
    }
    for (p, r) in &report.unchecked {
        if !report.unsupported.contains_key(p) {
            lines.push(format!("unchecked: {p} ({r})"));
        }
    }
    lines.extend(unsupported_lines(&report.unsupported));

    let mut skipped_counts: BTreeMap<&str, usize> = BTreeMap::new();
    for r in report.skipped.values() {
        *skipped_counts.entry(r.as_str()).or_insert(0) += 1;
    }
    for (r, n) in skipped_counts {
        lines.push(format!("skipped: {}, {r}", counted(n, "file")));
    }

    if !lines.is_empty() {
        lines.push(String::new());
    }

    lines.push("Mechanical checks".to_string());
    lines.push(format!(
        "summary: {}, {}",
        counted(totals.errors, "error"),
        counted(totals.warnings, "warning")
    ));
    lines.push(format!(
        "files: {}, {}, {}, {}",
        counted(report.checked_files, "checked file"),
        counted(report.unchecked.len(), "unchecked file"),
        counted(report.skipped.len(), "skipped file"),
        counted(report.missing.len(), "missing path"),
    ));
    if !report.findings.is_empty() {
        let by_check: Vec<String> = totals
            .by_check
            .iter()
            .map(|(c, n)| format!("{c} {n}"))
            .collect();
        lines.push(format!("by check: {}", by_check.join(", ")));
    }
    let status = if totals.verification_failures > 0 {
        "incomplete"
    } else {
        "complete"
    };
    lines.push(format!(
        "verification: {status}, {} failures",
        totals.verification_failures
    ));
    lines.join("\n")
}
