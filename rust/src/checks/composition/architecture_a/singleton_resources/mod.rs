mod file_facts;
#[cfg(test)]
mod findings_tests;
mod python_calls;
mod python_collect;
mod rust_facts;
#[cfg(test)]
mod rust_tests;
mod script_facts;
mod sites;
#[cfg(test)]
mod tests;
use crate::checks::definitions::{PathCheck, PathCheckContext};
use crate::imports::repository::graph::repository_import_graph_arc;
use crate::reports::findings::{Finding, Severity};
use crate::reports::outcomes::SingletonFacts;
use crate::syntax::{Language, ParsedFile};
use file_facts::{Outcomes, is_eligible, is_skipped};
use python_calls::extract_tree;
use rust_facts::{extract_rust_singletons, is_rust_eligible};
use rustc_hash::{FxHashMap, FxHashSet};
use script_facts::extract_script_singletons;
use sites::{SCRIPT_SUFFIXES, Sites, is_script_eligible};
pub const CHECK_ID: &str = "DEP-10";
const SUMMARY: &str = concat!(
    "Detects heavyweight singleton resources (database engines/pools, Prisma/Redis/Supabase/QueryClient/HTTP client pools, ",
    "AI/vector/cloud SDK clients, Rust HTTP/database/Redis clients and Tokio runtimes, and Python pydantic-settings ",
    "BaseSettings subclasses) constructed in more than one non-test Python, JS/TS, or Rust module. Tests, migrations, ",
    "alembic, scripts, and __main__.py are exempt. Cargo benches, examples, test helpers, and Rust test-support files ",
    "are also exempt."
);
pub const CHECK: PathCheck = PathCheck {
    check_id: CHECK_ID,
    title: "Duplicate Singleton Resource Construction",
    summary: SUMMARY,
    run: check_singleton_resources,
};
pub fn extract_singleton_facts_from_parsed(parsed: &ParsedFile) -> Option<SingletonFacts> {
    match parsed.language {
        Language::Python => is_eligible(&parsed.path).then(|| extract_tree(Some(&parsed.tree), &parsed.text)),
        Language::Rust => (is_rust_eligible(&parsed.path) && !parsed.is_test).then(|| extract_rust_singletons(parsed)),
        language if language.is_script() => {
            is_script_eligible(&parsed.path).then(|| extract_script_singletons(&parsed.text))
        }
        _ => None,
    }
}
fn input_languages(paths: &[String], outcomes: &Outcomes) -> (bool, bool, bool) {
    let has_python = paths
        .iter()
        .any(|path| path.ends_with(".py") && !is_skipped(outcomes, path));
    let has_script = paths.iter().any(|path| {
        let lowered = path.to_lowercase();
        SCRIPT_SUFFIXES.iter().any(|suffix| lowered.ends_with(suffix)) && !is_skipped(outcomes, path)
    });
    let has_rust = paths
        .iter()
        .any(|path| is_rust_eligible(path) && !is_skipped(outcomes, path));
    (has_python, has_script, has_rust)
}
fn duplicate(path: &str, line: usize, key: &(String, bool), others: &str) -> Finding {
    let decision = if key.1 { "settings" } else { "resource" };
    let how = if key.1 { "with @lru_cache or " } else { "" };
    Finding::code(
        path,
        line,
        CHECK_ID,
        Severity::Error,
        format!(
            "singleton {decision} '{}' constructed in multiple modules (also in {others}); construct once {how}in lifespan/composition root and inject it",
            key.0
        ),
    )
}
fn module_findings(
    key: &(String, bool),
    modules: &FxHashMap<String, usize>,
    checked: &FxHashSet<&String>,
) -> Vec<Finding> {
    if modules.len() <= 1 {
        return Vec::new();
    }
    modules
        .iter()
        .filter(|(path, _)| checked.contains(*path))
        .map(|(path, line)| {
            let mut others: Vec<&String> = modules.keys().filter(|other| *other != path).collect();
            others.sort();
            let others = others.iter().map(|other| other.as_str()).collect::<Vec<_>>().join(", ");
            duplicate(path, *line, key, &others)
        })
        .collect()
}
fn findings_for_sites(sites: &Sites, checked: &FxHashSet<&String>) -> Vec<Finding> {
    let mut findings = Vec::new();
    for ((_, key), modules) in sites {
        findings.extend(module_findings(key, modules, checked));
    }
    findings
        .sort_by(|left, right| (&left.path, left.line, &left.message).cmp(&(&right.path, right.line, &right.message)));
    findings
}
pub fn check_singleton_resources(ctx: &PathCheckContext) -> Vec<Finding> {
    let (paths, outcomes) = (ctx.files, ctx.outcomes);
    let (has_python, has_script, has_rust) = input_languages(paths, outcomes);
    if !has_python && !has_script && !has_rust {
        return Vec::new();
    }
    let graph = repository_import_graph_arc(paths);
    let checked: FxHashSet<&String> = paths.iter().filter(|path| !is_skipped(outcomes, path)).collect();
    let collected = sites::collect_sites(&graph.sources, outcomes, has_python, has_script, has_rust);
    findings_for_sites(&collected, &checked)
}
