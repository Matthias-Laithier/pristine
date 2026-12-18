use serde::Serialize;

use crate::checks::registry::{file_checks, path_checks};

const GROUP_ORDER: [&str; 5] = ["STR", "DEP", "SAFE", "TEST", "PROJ"];

pub const PROJECT_CHECKS: [(&str, &str, &str); 4] = [
    (
        "PROJ-1",
        "Makefile Contract",
        "Root Makefile targets and component Makefile locations.",
    ),
    (
        "PROJ-2",
        "Verification Gates",
        "The complete gate includes the fast gate.",
    ),
    (
        "PROJ-3",
        "Static Analysis",
        "Supported formatter, lint, type-checker configuration and gate commands.",
    ),
    (
        "PROJ-4",
        "Reproducible Dependencies",
        "Supported lockfiles, frozen installs and runtime declarations.",
    ),
];

#[derive(Debug, Clone, Serialize)]
pub struct CheckEntry {
    pub check_id: String,
    pub title: String,
    pub checked_by: String,
    pub summary: String,
}

impl CheckEntry {
    fn new(check_id: &str, title: &str, checked_by: &str, summary: &str) -> Self {
        Self {
            check_id: check_id.to_string(),
            title: title.to_string(),
            checked_by: checked_by.to_string(),
            summary: summary.to_string(),
        }
    }
}

fn check_order(check_id: &str) -> (usize, usize) {
    let (prefix, num_str) = check_id.split_once('-').unwrap_or((check_id, "0"));
    let group_idx = GROUP_ORDER
        .iter()
        .position(|&group| group == prefix)
        .unwrap_or(GROUP_ORDER.len());
    (group_idx, num_str.parse::<usize>().unwrap_or(0))
}

pub fn check_entries() -> Vec<CheckEntry> {
    let mut entries = Vec::with_capacity(100);
    for check in file_checks() {
        entries.push(CheckEntry::new(check.check_id, check.title, "check", check.summary));
    }
    for check in path_checks() {
        entries.push(CheckEntry::new(check.check_id, check.title, "check", check.summary));
    }
    for (id, title, summary) in PROJECT_CHECKS {
        entries.push(CheckEntry::new(id, title, "project", summary));
    }
    entries.sort_by_key(|entry| check_order(&entry.check_id));
    entries
}

pub fn matches_selector(check_id: &str, selector: &str) -> bool {
    let upper = selector.to_ascii_uppercase();
    check_id == upper || check_id.strip_prefix(&upper).is_some_and(|rest| rest.starts_with('-'))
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
        .filter(|selector| !entries.iter().any(|entry| matches_selector(&entry.check_id, selector)))
        .cloned()
        .collect();
    let matched: Vec<CheckEntry> = entries
        .into_iter()
        .filter(|entry| matches_filters(&entry.check_id, filters))
        .collect();
    (matched, unknown)
}

pub fn render_checks_json(entries: &[CheckEntry]) -> String {
    serde_json::to_string_pretty(entries).unwrap_or_else(|_| "[]".to_string())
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
