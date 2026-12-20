use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use crate::cli::architecture::graph::{reverse_adjacency, reverse_closure};
use crate::cli::architecture::paths::{posix_name, posix_parent, posix_parts};
use crate::cli::architecture::types::ImportEdge;
use crate::files::path_roles::is_test_path;

const GLOBAL_CONFIG_NAMES: &[&str] = &[
    "pyproject.toml",
    "package.json",
    "pristine.toml",
    "conftest.py",
    "Makefile",
];
const MIGRATION_DIRS: &[&str] = &["migrations", "alembic"];
const PERCENT_SCALE: i128 = 100;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ImpactReport {
    pub touched: Vec<String>,
    pub direct_dependents: Vec<String>,
    pub transitive_dependents: Vec<String>,
    pub total_production_files: usize,
    pub blast_radius_pct: f64,
    pub affected_features: Vec<String>,
    pub affected_tests: Vec<String>,
    pub global_impact: bool,
}

#[derive(Debug, Clone, Default)]
pub struct ImpactOptions {
    pub paths: Vec<PathBuf>,
    pub changed: bool,
    pub diff: Option<String>,
    pub tests_only: bool,
    pub json: bool,
    pub max_blast_radius: Option<i64>,
    pub exclude: Vec<String>,
}

pub fn is_global_impact_path(path: &str) -> bool {
    let name = posix_name(path);
    if GLOBAL_CONFIG_NAMES.contains(&name) || name.starts_with(".env") {
        return true;
    }
    if name.starts_with("tsconfig") && name.ends_with(".json") {
        return true;
    }
    if is_test_path(path) {
        return false;
    }
    let parts = posix_parts(path);
    let parent_count = parts.len().saturating_sub(1);
    parts[..parent_count]
        .iter()
        .any(|part| MIGRATION_DIRS.contains(&part.to_lowercase().as_str()))
}

pub fn compute_impact(touched: &[String], sources: &BTreeSet<String>, edges: &[ImportEdge]) -> ImpactReport {
    let touched_set: BTreeSet<String> = touched.iter().cloned().collect();
    let touched_sorted: Vec<String> = touched_set.iter().cloned().collect();
    let reverse = reverse_adjacency(edges);
    let visited = reverse_closure(&touched_sorted, &reverse);
    let closure: BTreeSet<String> = visited.difference(&touched_set).cloned().collect();
    let transitive = production_paths(closure.iter());
    let total_production = sources.iter().filter(|path| !is_test_path(path)).count();
    ImpactReport {
        blast_radius_pct: blast_percentage(transitive.len(), total_production),
        affected_features: affected_features(&touched_sorted, &transitive),
        affected_tests: production_tests(visited.iter()),
        global_impact: touched_sorted.iter().any(|path| is_global_impact_path(path)),
        direct_dependents: direct_dependents(&touched_sorted, &reverse, &touched_set),
        touched: touched_sorted,
        transitive_dependents: transitive,
        total_production_files: total_production,
    }
}

pub fn exceeds_blast_radius(report: &ImpactReport, max_blast_radius: Option<i64>) -> bool {
    let Some(maximum) = max_blast_radius else {
        return false;
    };
    let total = report.total_production_files;
    total > 0 && report.transitive_dependents.len() as i128 * PERCENT_SCALE > i128::from(maximum) * total as i128
}

fn direct_dependents(
    touched: &[String],
    reverse: &BTreeMap<String, BTreeSet<String>>,
    touched_set: &BTreeSet<String>,
) -> Vec<String> {
    let importers = touched.iter().filter_map(|path| reverse.get(path)).flatten();
    let direct: BTreeSet<&String> = importers.filter(|path| !touched_set.contains(*path)).collect();
    production_paths(direct.into_iter())
}

fn production_paths<'a>(paths: impl Iterator<Item = &'a String>) -> Vec<String> {
    paths.filter(|path| !is_test_path(path)).cloned().collect()
}

fn production_tests<'a>(paths: impl Iterator<Item = &'a String>) -> Vec<String> {
    paths.filter(|path| is_test_path(path)).cloned().collect()
}

fn blast_percentage(count: usize, total: usize) -> f64 {
    if total == 0 {
        0.0
    } else {
        round_one(count as f64 * 100.0 / total as f64)
    }
}

fn affected_features(touched: &[String], transitive: &[String]) -> Vec<String> {
    touched
        .iter()
        .chain(transitive.iter())
        .map(|path| posix_parent(path))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

pub(super) fn round_one(value: f64) -> f64 {
    match format!("{value:.1}").parse() {
        Ok(rounded) => rounded,
        Err(error) => {
            eprintln!("pristine: cannot round impact percentage: {error}");
            value
        }
    }
}
