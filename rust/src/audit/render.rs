use std::collections::HashMap;
use std::fmt::Write as _;

use serde::Serialize;

use crate::audit::models::{AuditReport, DependencyFinding, SourceEvidence};
use crate::audit::osv_json::parse_osv_json;
use crate::services::osv_scanner::ScannerResult;

pub const SCOPE: &str = "Native-extracted PyPI package/version known-advisory matches only; no installed-dependency, package-origin, full-project, or exploitability assurance. Fixed versions are contextual advisory releases, not upgrade recommendations.";
pub const TEXT_SCOPE: &str = "Scope: known-advisory matches in native uv.lock/PyPI records; no installed/origin/project/exploitability assurance.\nFixed releases are advisory context, not upgrade recommendations.";
pub const NEXT_STEP: &str = "Assess advisory findings and resolve verification gaps within the stated audit scope.";

#[derive(Serialize)]
struct JsonSummary {
    advisory_records: usize,
    packages: usize,
    sources: usize,
    verification_failures: usize,
    omitted: usize,
}

#[derive(Serialize)]
struct JsonDocument<'a> {
    scope: &'static str,
    verification_status: &'static str,
    summary: JsonSummary,
    findings: &'a [DependencyFinding],
    sources: &'a [SourceEvidence],
    problems: &'a [String],
    next_step: &'static str,
}

fn ascii_json<T: Serialize>(value: &T) -> String {
    let json = serde_json::to_string_pretty(value).unwrap_or_else(|_| "{}".to_string());
    let mut output = String::with_capacity(json.len());
    let mut in_string = false;
    let mut escaped = false;
    for character in json.chars() {
        if in_string && !escaped && !character.is_ascii() {
            let mut buffer = [0u16; 2];
            for unit in character.encode_utf16(&mut buffer) {
                let _ = write!(output, "\\u{unit:04x}");
            }
            continue;
        }
        output.push(character);
        if in_string {
            if escaped {
                escaped = false;
            } else if character == '\\' {
                escaped = true;
            } else if character == '"' {
                in_string = false;
            }
        } else if character == '"' {
            in_string = true;
        }
    }
    output
}

pub fn render_json(report: &AuditReport, limit: Option<usize>) -> String {
    let stop = limit.unwrap_or(report.findings.len()).min(report.findings.len());
    let counts = report.counts();
    let document = JsonDocument {
        scope: SCOPE,
        verification_status: if report.verification_failed() {
            "incomplete"
        } else {
            "complete"
        },
        summary: JsonSummary {
            advisory_records: counts.advisory_records,
            packages: counts.packages,
            sources: counts.sources,
            verification_failures: counts.verification_failures,
            omitted: report.findings.len() - stop,
        },
        findings: &report.findings[..stop],
        sources: &report.sources,
        problems: &report.problems,
        next_step: NEXT_STEP,
    };
    ascii_json(&document)
}

pub fn audit_evidence_problems(result: &ScannerResult, report: &AuditReport) -> Vec<String> {
    let mut problems = report.problems.clone();
    let target_matches = result.target_path.is_some()
        && report.sources.len() == 1
        && report.sources[0].path == result.target_path.as_deref().unwrap_or_default()
        && report.sources[0].source_type == "lockfile";
    if !target_matches && (result.target_path.is_some() || result.problem.is_none()) {
        problems.push("native source evidence does not match the requested lockfile".to_string());
    }
    if result.problem.is_none() && result.extracted_packages != Some(report.counts().packages) {
        problems.push("native extraction count contradicts its package evidence".to_string());
    }
    if (result.returncode == Some(0) && !report.findings.is_empty())
        || (result.returncode == Some(1) && report.findings.is_empty())
    {
        problems.push("OSV-Scanner exit status contradicts its advisory findings".to_string());
    }
    problems
}

pub fn evaluate_scanner(result: &ScannerResult) -> AuditReport {
    let initial = result.problem.iter().cloned().collect::<Vec<String>>();
    let report = parse_osv_json(&result.stdout, &initial);
    let problems = audit_evidence_problems(result, &report);
    AuditReport::new(report.findings, report.sources, problems)
}

pub fn audit_exit_code(report: &AuditReport) -> i32 {
    if report.verification_failed() {
        3
    } else if report.findings.is_empty() {
        0
    } else {
        1
    }
}

fn counted(count: usize, noun: &str) -> String {
    if count == 1 {
        format!("{count} {noun}")
    } else {
        format!("{count} {noun}s")
    }
}

fn finding_line(finding: &DependencyFinding) -> String {
    let mut details = vec![finding.advisory_id.clone()];
    if !finding.aliases.is_empty() {
        details.push(format!("aliases: {}", finding.aliases.join(", ")));
    }
    let fixed = if finding.fixed_versions.is_empty() {
        "not reported".to_string()
    } else {
        finding.fixed_versions.join(", ")
    };
    details.push(format!("fixed releases: {fixed}"));
    format!("    - {}", details.join("; "))
}

type SourceKey = (String, String);
type PackageKey = (String, String, String);

fn source_key(finding: &DependencyFinding) -> SourceKey {
    (finding.source_path.clone(), finding.source_type.clone())
}

fn package_key(finding: &DependencyFinding) -> PackageKey {
    (
        finding.ecosystem.clone(),
        finding.package.clone(),
        finding.version.clone(),
    )
}

fn push_ordered<K: Clone + Eq + std::hash::Hash>(order: &mut Vec<K>, values: &mut HashMap<K, usize>, key: K) {
    if !values.contains_key(&key) {
        order.push(key.clone());
    }
    *values.entry(key).or_default() += 1;
}

fn package_sections(report: &AuditReport, all: &[usize], shown: &[usize]) -> Vec<String> {
    let mut order = Vec::new();
    let mut records = HashMap::new();
    for index in all {
        push_ordered(&mut order, &mut records, package_key(&report.findings[*index]));
    }
    let mut grouped: HashMap<PackageKey, Vec<usize>> = HashMap::new();
    for index in shown {
        grouped
            .entry(package_key(&report.findings[*index]))
            .or_default()
            .push(*index);
    }
    let mut lines = Vec::new();
    for key in order {
        let count = records.get(&key).copied().unwrap_or_default();
        lines.push(format!(
            "  {} {}@{}; {}",
            key.0,
            key.1,
            key.2,
            counted(count, "advisory record")
        ));
        if let Some(indices) = grouped.get(&key) {
            lines.extend(indices.iter().map(|index| finding_line(&report.findings[*index])));
        }
    }
    lines
}

fn source_sections(report: &AuditReport, stop: usize) -> Vec<String> {
    let mut package_order = Vec::new();
    let mut packages = HashMap::new();
    for source in &report.sources {
        let key = (source.path.clone(), source.source_type.clone());
        if !packages.contains_key(&key) {
            package_order.push(key.clone());
        }
        *packages.entry(key).or_insert(0usize) += source.package_count;
    }
    let mut finding_order = Vec::new();
    let mut by_source: HashMap<SourceKey, Vec<usize>> = HashMap::new();
    for (index, finding) in report.findings.iter().enumerate() {
        let key = source_key(finding);
        if !by_source.contains_key(&key) {
            finding_order.push(key.clone());
        }
        by_source.entry(key).or_default().push(index);
    }
    let mut order = finding_order;
    order.extend(package_order.into_iter().filter(|key| !by_source.contains_key(key)));
    let mut lines = Vec::new();
    for key in order {
        let empty = Vec::new();
        let all = by_source.get(&key).unwrap_or(&empty);
        let shown: Vec<usize> = all.iter().copied().filter(|index| *index < stop).collect();
        lines.push(String::new());
        lines.push(format!("{} ({})", key.0, key.1));
        lines.push(format!(
            "  {}; {}",
            counted(packages.get(&key).copied().unwrap_or_default(), "package"),
            counted(all.len(), "advisory record")
        ));
        lines.extend(package_sections(report, all, &shown));
    }
    lines
}

pub fn render_text(report: &AuditReport, limit: Option<usize>) -> String {
    let stop = limit.unwrap_or(report.findings.len()).min(report.findings.len());
    let mut lines = vec!["Dependency audit".to_string(), TEXT_SCOPE.to_string()];
    lines.extend(source_sections(report, stop));
    let omitted = report.findings.len() - stop;
    if omitted > 0 {
        lines.push(format!(
            "... {omitted} findings omitted; raise --max or remove --max to see them all"
        ));
    }
    lines.extend(report.problems.iter().map(|problem| format!("verify: {problem}")));
    if !report.verification_failed() && report.findings.is_empty() {
        lines.push("No known advisory matches; not proof of security.".to_string());
    }
    let counts = report.counts();
    lines.push(format!(
        "summary: {} advisory records, {} packages, {} sources, {} verification failures",
        counts.advisory_records, counts.packages, counts.sources, counts.verification_failures
    ));
    lines.push(format!(
        "verification: {}",
        if report.verification_failed() {
            "incomplete"
        } else {
            "complete"
        }
    ));
    lines.join("\n")
}
