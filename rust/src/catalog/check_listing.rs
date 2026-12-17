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

fn check_order(check_id: &str) -> (usize, usize) {
    let (prefix, num_str) = check_id.split_once('-').unwrap_or((check_id, "0"));
    let group_idx = GROUP_ORDER
        .iter()
        .position(|&g| g == prefix)
        .unwrap_or(GROUP_ORDER.len());
    let num = num_str.parse::<usize>().unwrap_or(0);
    (group_idx, num)
}

pub fn check_entries() -> Vec<CheckEntry> {
    let mut entries = Vec::with_capacity(100);
    for check in file_checks() {
        entries.push(CheckEntry {
            check_id: check.check_id.to_string(),
            title: check.title.to_string(),
            checked_by: "check".to_string(),
            summary: check.summary.to_string(),
        });
    }
    for check in path_checks() {
        entries.push(CheckEntry {
            check_id: check.check_id.to_string(),
            title: check.title.to_string(),
            checked_by: "check".to_string(),
            summary: check.summary.to_string(),
        });
    }
    for (id, title, summary) in PROJECT_CHECKS {
        entries.push(CheckEntry {
            check_id: id.to_string(),
            title: title.to_string(),
            checked_by: "project".to_string(),
            summary: summary.to_string(),
        });
    }
    entries.sort_by_key(|e| check_order(&e.check_id));
    entries
}

pub fn matches_selector(check_id: &str, selector: &str) -> bool {
    let upper = selector.to_ascii_uppercase();
    if check_id == upper {
        return true;
    }
    check_id
        .strip_prefix(&upper)
        .is_some_and(|rest| rest.starts_with('-'))
}

pub fn select_entries(filters: &[String]) -> (Vec<CheckEntry>, Vec<String>) {
    let entries = check_entries();
    if filters.is_empty() {
        return (entries, Vec::new());
    }
    let unknown: Vec<String> = filters
        .iter()
        .filter(|sel| !entries.iter().any(|e| matches_selector(&e.check_id, sel)))
        .cloned()
        .collect();
    let matched: Vec<CheckEntry> = entries
        .into_iter()
        .filter(|e| filters.iter().any(|sel| matches_selector(&e.check_id, sel)))
        .collect();
    (matched, unknown)
}

pub fn render_checks_json(entries: &[CheckEntry]) -> String {
    serde_json::to_string_pretty(entries).unwrap_or_else(|_| "[]".to_string())
}

pub fn render_checks_text(entries: &[CheckEntry]) -> String {
    entries
        .iter()
        .map(|e| format!("{} {} ({}): {}", e.check_id, e.title, e.checked_by, e.summary))
        .collect::<Vec<_>>()
        .join("\n")
}
