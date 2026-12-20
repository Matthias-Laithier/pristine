use super::ownership_calls::file_ownership_findings;
use super::shared::{CHECK_ID, RelPaths, Sources, external_imports, isolated_group, module_matches, reason_suffix};
use crate::contract::{BoundaryRule, ForbiddenImportRule, OwnershipRule, matches_glob};
use crate::imports::edges::{ImportEdge, SourceFile};
use crate::reports::findings::{Finding, Severity};
use rustc_hash::FxHashSet;
fn edge_boundary_finding(edge: &ImportEdge, rule: &BoundaryRule, rel_paths: &RelPaths) -> Option<Finding> {
    let source = rel_paths.get(&edge.source)?;
    if !matches_glob(source, &rule.source) {
        return None;
    }
    let target = rel_paths.get(&edge.target)?;
    if !rule.forbid.iter().any(|item| matches_glob(target, item)) {
        return None;
    }
    Some(Finding::code(
        edge.source.clone(),
        edge.line,
        CHECK_ID,
        Severity::Error,
        format!(
            "forbidden cross-boundary import of '{}'{}",
            edge.target,
            reason_suffix(&rule.reason)
        ),
    ))
}
pub fn boundary_findings(
    edges: &[ImportEdge],
    checked: &FxHashSet<String>,
    rules: &[BoundaryRule],
    rel_paths: &RelPaths,
) -> Vec<Finding> {
    edges
        .iter()
        .filter(|edge| checked.contains(&edge.source))
        .flat_map(|edge| rules.iter().map(move |rule| (edge, rule)))
        .filter_map(|(edge, rule)| edge_boundary_finding(edge, rule, rel_paths))
        .collect()
}
fn edge_isolated_finding(edge: &ImportEdge, pattern: &str, rel_paths: &RelPaths) -> Option<Finding> {
    let source_feature = isolated_group(rel_paths.get(&edge.source)?, pattern)?;
    let target_feature = isolated_group(rel_paths.get(&edge.target)?, pattern)?;
    if source_feature == target_feature {
        return None;
    }
    Some(Finding::code(
        edge.source.clone(),
        edge.line,
        CHECK_ID,
        Severity::Error,
        format!(
            "isolated feature '{source_feature}' imports sibling feature '{target_feature}' ({}); extract shared contracts to a lower shared module",
            edge.target
        ),
    ))
}
pub fn isolated_findings(
    edges: &[ImportEdge],
    checked: &FxHashSet<String>,
    patterns: &[String],
    rel_paths: &RelPaths,
) -> Vec<Finding> {
    edges
        .iter()
        .filter(|edge| checked.contains(&edge.source))
        .flat_map(|edge| patterns.iter().map(move |pattern| (edge, pattern)))
        .filter_map(|(edge, pattern)| edge_isolated_finding(edge, pattern, rel_paths))
        .collect()
}
fn import_rule_finding(path: &str, imported: &str, line: usize, rule: &ForbiddenImportRule) -> Option<Finding> {
    if !module_matches(imported, &rule.module) {
        return None;
    }
    Some(Finding::code(
        path,
        line,
        CHECK_ID,
        Severity::Error,
        format!("forbidden import '{imported}'{}", reason_suffix(&rule.reason)),
    ))
}
fn import_findings_at(path: &str, imported: &str, line: usize, rules: &[&ForbiddenImportRule]) -> Vec<Finding> {
    rules
        .iter()
        .filter_map(|rule| import_rule_finding(path, imported, line, rule))
        .collect()
}
fn file_forbidden_findings(source: &SourceFile, rules: &[ForbiddenImportRule], rel_paths: &RelPaths) -> Vec<Finding> {
    let relative = rel_paths.get(&source.path).map(String::as_str).unwrap_or(&source.path);
    let active: Vec<&ForbiddenImportRule> = rules
        .iter()
        .filter(|rule| !rule.allow_in.iter().any(|pattern| matches_glob(relative, pattern)))
        .collect();
    if active.is_empty() {
        return Vec::new();
    }
    external_imports(source)
        .into_iter()
        .flat_map(|(imported, line)| import_findings_at(&source.path, &imported, line, &active))
        .collect()
}
pub fn forbidden_import_findings(
    sources: &Sources,
    checked: &FxHashSet<String>,
    rules: &[ForbiddenImportRule],
    rel_paths: &RelPaths,
) -> Vec<Finding> {
    if rules.is_empty() {
        return Vec::new();
    }
    let mut paths: Vec<&String> = checked.iter().collect();
    paths.sort();
    let mut findings = Vec::new();
    for path in paths {
        if let Some(source) = sources.get(path) {
            findings.extend(file_forbidden_findings(source, rules, rel_paths));
        }
    }
    findings
}
pub fn ownership_findings(
    sources: &Sources,
    checked: &FxHashSet<String>,
    rules: &[OwnershipRule],
    rel_paths: &RelPaths,
) -> Vec<Finding> {
    if rules.is_empty() {
        return Vec::new();
    }
    let mut paths: Vec<&String> = checked.iter().collect();
    paths.sort();
    let mut findings = Vec::new();
    for path in paths {
        if let Some(source) = sources.get(path) {
            findings.extend(file_ownership_findings(source, rules, rel_paths));
        }
    }
    findings
}
