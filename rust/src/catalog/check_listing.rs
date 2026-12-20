use rustc_hash::FxHashMap;
use serde::Serialize;

use crate::checks::definitions::FindingScope;

use crate::checks::registry::{check_order, file_checks, path_checks, project_checks};

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    File,
    Path,
    Project,
}

#[derive(Debug, Clone, Serialize)]
pub struct CheckEntry {
    pub check_id: &'static str,
    pub title: &'static str,
    pub checked_by: &'static str,
    pub scope: Scope,
    pub summary: &'static str,
    pub languages: &'static [&'static str],
}

impl CheckEntry {
    fn new(
        check_id: &'static str,
        title: &'static str,
        scope: Scope,
        summary: &'static str,
        languages: &'static [&'static str],
    ) -> Self {
        Self {
            check_id,
            title,
            checked_by: if matches!(scope, Scope::Project) {
                "project"
            } else {
                "check"
            },
            scope,
            summary,
            languages,
        }
    }
}

pub(crate) fn finding_scope(id: &str) -> FindingScope {
    static SCOPES: std::sync::LazyLock<FxHashMap<&str, FindingScope>> = std::sync::LazyLock::new(|| {
        file_checks()
            .iter()
            .map(|check| (check.check_id, check.anchor))
            .chain(path_checks().iter().map(|check| (check.check_id, check.anchor)))
            .chain(project_checks().iter().map(|check| (check.check_id, check.anchor)))
            .collect()
    });
    SCOPES.get(id).copied().unwrap_or(FindingScope::Line)
}

pub fn check_entries() -> Vec<CheckEntry> {
    let mut entries = Vec::with_capacity(file_checks().len() + path_checks().len() + project_checks().len());
    for check in file_checks() {
        entries.push(CheckEntry::new(
            check.check_id,
            check.title,
            Scope::File,
            check.summary,
            check.languages.names(),
        ));
    }
    for check in path_checks() {
        entries.push(CheckEntry::new(
            check.check_id,
            check.title,
            Scope::Path,
            check.summary,
            check.languages,
        ));
    }
    entries.extend(
        project_checks()
            .iter()
            .map(|check| CheckEntry::new(check.check_id, check.title, Scope::Project, check.summary, &[])),
    );
    entries.sort_by_key(|entry| (check_order(entry.check_id), entry.check_id));
    entries
}

pub fn matches_selector(check_id: &str, selector: &str) -> bool {
    let Some((prefix, rest)) = check_id.split_at_checked(selector.len()) else {
        return false;
    };
    prefix.eq_ignore_ascii_case(selector) && (rest.is_empty() || rest.starts_with('-'))
}

fn matches_filters(check_id: &str, filters: &[String]) -> bool {
    filters.iter().any(|selector| matches_selector(check_id, selector))
}

pub fn select_entries(filters: &[String]) -> (Vec<CheckEntry>, Vec<String>) {
    let entries = check_entries();
    if filters.is_empty() {
        return (entries, Vec::new());
    }
    let unknown: Vec<String> = filters
        .iter()
        .filter(|selector| !entries.iter().any(|entry| matches_selector(entry.check_id, selector)))
        .cloned()
        .collect();
    let matched: Vec<CheckEntry> = entries
        .into_iter()
        .filter(|entry| matches_filters(entry.check_id, filters))
        .collect();
    (matched, unknown)
}

fn render_entry(entry: &CheckEntry) -> String {
    let id = &entry.check_id;
    let title = &entry.title;
    let kind = &entry.checked_by;
    let summary = &entry.summary;
    format!("{id} {title} ({kind}): {summary}")
}

pub fn render_checks_text(entries: &[CheckEntry]) -> String {
    entries.iter().map(render_entry).collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selectors_require_a_complete_group_or_id() {
        for selector in ["str", "STR-10", "str-10"] {
            assert!(matches_selector("STR-10", selector));
        }
        for selector in ["", "STR-", "STR-1", "str-100", "é"] {
            assert!(!matches_selector("STR-10", selector));
        }
    }
}
