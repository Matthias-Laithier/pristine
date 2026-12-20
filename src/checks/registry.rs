use std::collections::BTreeSet;
use std::sync::LazyLock;

use crate::checks::definitions::{FileCheck, PathCheck, ProjectCheck, VisitorFileCheck};
use crate::checks::rules::{RegisteredCheck, discovered_checks};
use crate::syntax::Language;

static REGISTRY: LazyLock<Registry> = LazyLock::new(build_registry);
static FILE_CHECKS_BY_LANG: LazyLock<[Vec<&'static FileCheck>; 5]> = LazyLock::new(|| by_language(applicable));
static DIRECT_CHECKS_BY_LANG: LazyLock<[Vec<&'static FileCheck>; 5]> = LazyLock::new(|| by_language(applicable_direct));
static VISITORS_BY_LANG: LazyLock<[Vec<&'static VisitorFileCheck>; 5]> =
    LazyLock::new(|| by_language(applicable_visitors));

fn by_language<T>(build: fn(Language) -> Vec<T>) -> [Vec<T>; 5] {
    [
        build(Language::Python),
        build(Language::TypeScript),
        build(Language::Tsx),
        build(Language::JavaScript),
        build(Language::Rust),
    ]
}

#[derive(Default)]
struct Registry {
    file_checks: Vec<&'static FileCheck>,
    file_visitors: Vec<&'static VisitorFileCheck>,
    path_checks: Vec<&'static PathCheck>,
    project_checks: Vec<&'static ProjectCheck>,
}

fn build_registry() -> Registry {
    let mut registry = Registry::default();
    for check in discovered_checks() {
        match check {
            RegisteredCheck::Visitor(check) => {
                registry.file_checks.push(&check.check);
                registry.file_visitors.push(check);
            }
            RegisteredCheck::File(check) => registry.file_checks.push(check),
            RegisteredCheck::Path(check) => registry.path_checks.push(check),
            RegisteredCheck::Project(check) => registry.project_checks.push(check),
        }
    }
    assert_unique_ids(&registry);
    registry
        .file_checks
        .sort_by_key(|check| (check_order(check.check_id), check.check_id));
    registry
        .file_visitors
        .sort_by_key(|check| (check_order(check.check_id), check.check_id));
    registry
        .path_checks
        .sort_by_key(|check| (check_order(check.check_id), check.check_id));
    registry
        .project_checks
        .sort_by_key(|check| (check_order(check.check_id), check.check_id));
    registry
}

fn assert_unique_ids(registry: &Registry) {
    let ids = registry
        .file_checks
        .iter()
        .map(|check| check.check_id)
        .chain(registry.path_checks.iter().map(|check| check.check_id))
        .chain(registry.project_checks.iter().map(|check| check.check_id));
    let duplicates = duplicate_check_ids(ids);
    assert!(
        duplicates.is_empty(),
        "duplicate check IDs registered: {}",
        duplicates.join(", ")
    );
}

fn duplicate_check_ids<'a>(ids: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut duplicates = BTreeSet::new();
    for check_id in ids {
        if !seen.insert(check_id) {
            duplicates.insert(check_id.to_string());
        }
    }
    duplicates.into_iter().collect()
}

fn applicable(language: Language) -> Vec<&'static FileCheck> {
    REGISTRY
        .file_checks
        .iter()
        .copied()
        .filter(|check| check.languages.supports(language))
        .collect()
}

fn applicable_visitors(language: Language) -> Vec<&'static VisitorFileCheck> {
    REGISTRY
        .file_visitors
        .iter()
        .copied()
        .filter(|check| check.languages.supports(language) && !check.visitor.kinds(language).is_empty())
        .collect()
}

fn applicable_direct(language: Language) -> Vec<&'static FileCheck> {
    let visitor_ids: BTreeSet<&str> = file_visitors_for(language).iter().map(|check| check.check_id).collect();
    REGISTRY
        .file_checks
        .iter()
        .copied()
        .filter(|check| check.languages.supports(language) && !visitor_ids.contains(check.check_id))
        .collect()
}

pub(crate) fn check_order(check_id: &str) -> (usize, Option<usize>) {
    let (prefix, num_str) = check_id.split_once('-').unwrap_or((check_id, ""));
    let group_idx = match prefix {
        "STR" => 0,
        "DEP" => 1,
        "SAFE" => 2,
        "TEST" => 3,
        "PROJ" => 4,
        _ => 5,
    };
    (group_idx, num_str.parse().ok())
}

pub fn file_checks() -> &'static [&'static FileCheck] {
    &REGISTRY.file_checks
}

pub fn file_checks_for(language: Language) -> &'static [&'static FileCheck] {
    &FILE_CHECKS_BY_LANG[language as usize]
}

pub fn direct_file_checks_for(language: Language) -> &'static [&'static FileCheck] {
    &DIRECT_CHECKS_BY_LANG[language as usize]
}

pub fn file_visitors_for(language: Language) -> &'static [&'static VisitorFileCheck] {
    &VISITORS_BY_LANG[language as usize]
}

pub fn path_checks() -> &'static [&'static PathCheck] {
    &REGISTRY.path_checks
}

pub fn project_checks() -> &'static [&'static ProjectCheck] {
    &REGISTRY.project_checks
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_discovers_migrated_rule_in_sorted_order() {
        let path_ids: Vec<&str> = path_checks().iter().map(|check| check.check_id).collect();
        assert!(path_ids.contains(&"STR-7"));
        let mut sorted = path_ids.clone();
        sorted.sort_by_key(|id| (check_order(id), *id));
        assert_eq!(path_ids, sorted);

        let file_ids: Vec<&str> = file_checks().iter().map(|check| check.check_id).collect();
        let mut sorted_files = file_ids.clone();
        sorted_files.sort_by_key(|id| (check_order(id), *id));
        assert_eq!(file_ids, sorted_files);

        let projects: Vec<_> = project_checks().iter().map(|check| check.check_id).collect();
        assert!(projects.contains(&"PROJ-1"));
        assert!(duplicate_check_ids(file_ids.into_iter().chain(path_ids).chain(projects)).is_empty());
    }

    #[test]
    fn duplicate_detection_reports_each_id_once() {
        assert!(duplicate_check_ids(["STR-1", "STR-2", "STR-7", "DEP-3"]).is_empty());
        assert_eq!(duplicate_check_ids(["STR-1", "STR-1", "STR-7"]), vec!["STR-1"]);
        assert_eq!(duplicate_check_ids(["STR-1", "STR-7", "STR-7", "STR-7"]), vec!["STR-7"]);
        assert_eq!(
            duplicate_check_ids(["STR-7", "DEP-1", "STR-7", "DEP-1"]),
            vec!["DEP-1", "STR-7"]
        );
    }
}
