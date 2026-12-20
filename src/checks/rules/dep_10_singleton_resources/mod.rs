#[cfg(test)]
mod findings_tests;
#[cfg(test)]
mod rust_tests;
#[cfg(test)]
mod tests;

use rustc_hash::{FxHashMap, FxHashSet};

use crate::checks::composition::architecture_a::singleton_facts::{
    InputLanguages, Outcomes, SCRIPT_SUFFIXES, Sites, collect_sites, is_rust_eligible, is_skipped,
};
use crate::checks::definitions::{Fact, FindingScope, PathCheck, PathCheckContext, SOURCE_LANGUAGES};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::imports::repository::graph::repository_import_graph_arc;
use crate::reports::findings::{Finding, Severity};

pub const CHECK_ID: &str = "DEP-10";

pub const CHECK: PathCheck = PathCheck {
    languages: SOURCE_LANGUAGES,
    check_id: CHECK_ID,
    anchor: FindingScope::FileWithLine,
    facts: &[Fact::Imports, Fact::Singletons],
    title: "Duplicate Singleton Resource Construction",
    summary: concat!(
        "Detects heavyweight singleton resources (database engines/pools, Prisma/Redis/Supabase/QueryClient/HTTP client pools, ",
        "AI/vector/cloud SDK clients, Rust HTTP/database/Redis clients and Tokio runtimes, and Python pydantic-settings ",
        "BaseSettings subclasses) constructed in more than one non-test Python, JS/TS, or Rust module. Tests, migrations, ",
        "alembic, scripts, and __main__.py are exempt. Cargo benches, examples, test helpers, and Rust test-support files ",
        "are also exempt."
    ),
    run: check_singleton_resources,
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::path(
    "src/one.rs",
    &[
        ("src/lib.rs", "pub mod one;\npub mod two;\n"),
        (
            "src/one.rs",
            "pub fn make() -> reqwest::Client { reqwest::Client::new() }\n",
        ),
        (
            "src/two.rs",
            "pub fn make() -> reqwest::Client { reqwest::Client::new() }\n",
        ),
    ],
));

fn input_languages(paths: &[String], outcomes: &Outcomes) -> InputLanguages {
    let python = paths
        .iter()
        .any(|path| path.ends_with(".py") && !is_skipped(outcomes, path));
    let script = paths.iter().any(|path| {
        let lowered = path.to_lowercase();
        SCRIPT_SUFFIXES.iter().any(|suffix| lowered.ends_with(suffix)) && !is_skipped(outcomes, path)
    });
    let rust = paths
        .iter()
        .any(|path| is_rust_eligible(path) && !is_skipped(outcomes, path));
    InputLanguages { python, script, rust }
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
    if modules.len() < 2 {
        return Vec::new();
    }
    modules
        .iter()
        .filter(|(path, _)| checked.contains(path))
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
    let languages = input_languages(paths, outcomes);
    if languages.is_empty() {
        return Vec::new();
    }
    let graph = repository_import_graph_arc(paths);
    let checked: FxHashSet<&String> = paths.iter().filter(|path| !is_skipped(outcomes, path)).collect();
    let collected = collect_sites(&graph.sources, outcomes, languages);
    findings_for_sites(&collected, &checked)
}
