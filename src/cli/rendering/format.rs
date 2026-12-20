use std::collections::BTreeMap;
use std::path::Path;

use rustc_hash::FxHashMap;

use crate::catalog::check_listing::finding_scope;
use crate::checks::definitions::FindingScope;
use crate::reports::findings::{Finding, FindingKind};
use crate::reports::report::{Report, ReportTotals};

const TOP_UNSUPPORTED_EXTS: usize = 8;

#[derive(Default)]
pub struct SnippetCache {
    lines: FxHashMap<String, Option<Vec<String>>>,
}

impl SnippetCache {
    pub fn for_finding(&mut self, finding: &Finding) -> Option<String> {
        if is_file_finding(finding) {
            return None;
        }
        if !self.lines.contains_key(&finding.path) {
            self.lines.insert(finding.path.clone(), read_lines(&finding.path));
        }
        self.lines
            .get(&finding.path)?
            .as_deref()?
            .get(finding.line.checked_sub(1)?)
            .map(|line| line.trim().to_string())
            .filter(|line| !line.is_empty())
    }
}

fn read_lines(path: &str) -> Option<Vec<String>> {
    match std::fs::read(path) {
        Ok(bytes) => Some(String::from_utf8_lossy(&bytes).lines().map(str::to_string).collect()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => {
            eprintln!("pristine: cannot read snippet from {path}: {error}");
            None
        }
    }
}

pub fn counted(count: usize, noun: &str) -> String {
    if count == 1 {
        format!("{count} {noun}")
    } else {
        format!("{count} {noun}s")
    }
}

pub(crate) fn is_file_finding(finding: &Finding) -> bool {
    let scope = finding_scope(&finding.check_id);
    let first_line =
        finding.line == 1 && (finding.kind == FindingKind::Verification || scope == FindingScope::FileOnFirstLine);
    finding.line == 0 || scope == FindingScope::File || first_line
}

pub(crate) fn location(finding: &Finding) -> String {
    if is_file_finding(finding) {
        "file".to_string()
    } else {
        format!("line {}", finding.line)
    }
}

pub(crate) fn verification_prefix(finding: &Finding) -> &'static str {
    if finding.kind == FindingKind::Verification {
        "verify "
    } else {
        ""
    }
}

pub fn unsupported_lines(unsupported: &BTreeMap<String, String>) -> Vec<String> {
    group_by_reason(unsupported)
        .into_iter()
        .map(|(reason, paths)| {
            let top: Vec<String> = extension_counts(&paths)
                .into_iter()
                .map(|(extension, count)| format!("{extension} {count}"))
                .collect();
            let suffix = if top.is_empty() {
                String::new()
            } else {
                format!(" ({})", top.join(", "))
            };
            format!("unsupported: {}, {reason}{suffix}", counted(paths.len(), "file"))
        })
        .collect()
}

fn group_by_reason(unsupported: &BTreeMap<String, String>) -> BTreeMap<&str, Vec<&str>> {
    let mut grouped: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (path, reason) in unsupported {
        grouped.entry(reason.as_str()).or_default().push(path.as_str());
    }
    grouped
}

fn extension_counts(paths: &[&str]) -> Vec<(String, usize)> {
    let mut counts: FxHashMap<String, usize> = FxHashMap::default();
    for path in paths {
        *counts.entry(extension_key(path)).or_insert(0) += 1;
    }
    let mut ranked: Vec<(String, usize)> = counts.into_iter().collect();
    ranked.sort_by(|first, second| second.1.cmp(&first.1).then_with(|| first.0.cmp(&second.0)));
    ranked.truncate(TOP_UNSUPPORTED_EXTS);
    ranked
}

fn extension_key(path: &str) -> String {
    let file = Path::new(path);
    match file.extension().and_then(|extension| extension.to_str()) {
        Some(extension) => format!(".{}", extension.to_ascii_lowercase()),
        None => file
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or(path)
            .to_string(),
    }
}

pub(crate) fn summary_lines(report: &Report, totals: &ReportTotals) -> Vec<String> {
    let mut lines = vec![
        "Mechanical checks".to_string(),
        format!(
            "summary: {}, {}",
            counted(totals.errors, "error"),
            counted(totals.warnings, "warning")
        ),
        files_line(report),
    ];
    if !report.findings.is_empty() {
        lines.push(by_check_line(totals));
    }
    lines.push(verification_line(totals));
    lines
}

fn files_line(report: &Report) -> String {
    format!(
        "files: {}, {}, {}, {}",
        counted(report.checked_files, "checked file"),
        counted(report.unchecked.len(), "unchecked file"),
        counted(report.skipped.len(), "skipped file"),
        counted(report.missing.len(), "missing path"),
    )
}

fn by_check_line(totals: &ReportTotals) -> String {
    let by_check: Vec<String> = totals
        .by_check
        .iter()
        .map(|(check_id, count)| format!("{check_id} {count}"))
        .collect();
    format!("by check: {}", by_check.join(", "))
}

fn verification_line(totals: &ReportTotals) -> String {
    let status = if totals.verification_failures > 0 {
        "incomplete"
    } else {
        "complete"
    };
    format!("verification: {status}, {} failures", totals.verification_failures)
}

pub(crate) fn scope_lines(report: &Report) -> Vec<String> {
    let mut lines: Vec<String> = report.missing.iter().map(|path| format!("missing: {path}")).collect();
    for (path, reason) in &report.unchecked {
        if !report.unsupported.contains_key(path) {
            lines.push(format!("unchecked: {path} ({reason})"));
        }
    }
    lines.extend(unsupported_lines(&report.unsupported));
    lines
}

pub(crate) fn skipped_lines(report: &Report) -> Vec<String> {
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for reason in report.skipped.values() {
        *counts.entry(reason.as_str()).or_insert(0) += 1;
    }
    counts
        .into_iter()
        .map(|(reason, count)| format!("skipped: {}, {reason}", counted(count, "file")))
        .collect()
}
