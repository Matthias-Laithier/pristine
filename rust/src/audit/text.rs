use std::collections::HashMap;
use std::hash::Hash;

use crate::audit::models::{AuditReport, DependencyFinding};

pub const TEXT_SCOPE: &str = "Scope: known-advisory matches in native uv.lock/PyPI records; no installed/origin/project/exploitability assurance.\nFixed releases are advisory context, not upgrade recommendations.";

type SourceKey = (String, String);
type PackageKey = (String, String, String);

#[derive(Default)]
struct PackageGroup {
    records: usize,
    shown: Vec<usize>,
}

#[derive(Default)]
struct SourceGroup {
    packages: usize,
    records: usize,
    order: Vec<PackageKey>,
    by_package: HashMap<PackageKey, PackageGroup>,
}

fn counted(count: usize, noun: &str) -> String {
    let suffix = if count == 1 { "" } else { "s" };
    format!("{count} {noun}{suffix}")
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

fn ordered_entry<'a, K: Clone + Eq + Hash, V: Default>(
    order: &mut Vec<K>,
    values: &'a mut HashMap<K, V>,
    key: K,
) -> &'a mut V {
    if !values.contains_key(&key) {
        order.push(key.clone());
    }
    values.entry(key).or_default()
}

fn source_groups(report: &AuditReport, stop: usize) -> (Vec<SourceKey>, HashMap<SourceKey, SourceGroup>) {
    let mut order = Vec::new();
    let mut groups: HashMap<SourceKey, SourceGroup> = HashMap::new();
    for (index, finding) in report.findings.iter().enumerate() {
        let source = ordered_entry(&mut order, &mut groups, source_key(finding));
        source.records += 1;
        let package = ordered_entry(&mut source.order, &mut source.by_package, package_key(finding));
        package.records += 1;
        if index < stop {
            package.shown.push(index);
        }
    }
    for source in &report.sources {
        let key = (source.path.clone(), source.source_type.clone());
        ordered_entry(&mut order, &mut groups, key).packages += source.package_count;
    }
    (order, groups)
}

fn package_lines(report: &AuditReport, key: &PackageKey, group: &PackageGroup) -> Vec<String> {
    let mut lines = vec![format!(
        "  {} {}@{}; {}",
        key.0,
        key.1,
        key.2,
        counted(group.records, "advisory record")
    )];
    lines.extend(group.shown.iter().map(|index| finding_line(&report.findings[*index])));
    lines
}

fn source_lines(report: &AuditReport, key: &SourceKey, group: &SourceGroup) -> Vec<String> {
    let mut lines = vec![
        String::new(),
        format!("{} ({})", key.0, key.1),
        format!(
            "  {}; {}",
            counted(group.packages, "package"),
            counted(group.records, "advisory record")
        ),
    ];
    for package in &group.order {
        if let Some(group) = group.by_package.get(package) {
            lines.extend(package_lines(report, package, group));
        }
    }
    lines
}

fn source_sections(report: &AuditReport, stop: usize) -> Vec<String> {
    let (order, groups) = source_groups(report, stop);
    let mut lines = Vec::new();
    for key in order {
        if let Some(group) = groups.get(&key) {
            lines.extend(source_lines(report, &key, group));
        }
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
    lines.push(format!("verification: {}", report.verification_status()));
    lines.join("\n")
}
