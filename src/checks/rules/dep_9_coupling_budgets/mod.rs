use self::coupling::{
    CHECK_ID, CouplingMap, FAN_OUT_ERROR, FAN_OUT_WARN, HUB_MAX_INSTABILITY, HUB_MIN_CA, HUB_MIN_CE, PYTHON_INIT,
    candidate_paths, coupling_sets,
};
use crate::checks::composition::architecture_a::common::{Sources, TestCache, path_name};
use crate::checks::definitions::{Fact, FindingScope, PathCheck, PathCheckContext, SOURCE_LANGUAGES};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::imports::barrels::is_pure_barrel_source;
use crate::imports::repository::graph::repository_import_graph_arc;
use crate::reports::findings::{Finding, Severity};
use rustc_hash::{FxHashMap, FxHashSet};
mod coupling;
#[cfg(test)]
mod tests;

pub const CHECK: PathCheck = PathCheck {
    languages: SOURCE_LANGUAGES,
    check_id: CHECK_ID,
    anchor: FindingScope::FileWithLine,
    facts: &[Fact::Imports],
    title: "Module Fan-Out and Unstable Hubs",
    summary: concat!(
        "Measures per-module internal efferent coupling (Ce, excluding intra-package helpers in nested feature directories) and afferent coupling (Ca). ",
        "Warns when Ce > 12, errors when Ce > 20, and warns on unstable hubs (Ca >= 8, Ce >= 5, Ce / (Ca + Ce) > 0.35). Skips tests, pure barrels, and composition roots."
    ),
    run: check_coupling_budgets,
};

#[cfg(test)]
const HUB_SOURCE: &str = concat!(
    "use crate::leaves::m01::f01;\n",
    "use crate::leaves::m02::f02;\n",
    "use crate::leaves::m03::f03;\n",
    "use crate::leaves::m04::f04;\n",
    "use crate::leaves::m05::f05;\n",
    "use crate::leaves::m06::f06;\n",
    "use crate::leaves::m07::f07;\n",
    "use crate::leaves::m08::f08;\n",
    "use crate::leaves::m09::f09;\n",
    "use crate::leaves::m10::f10;\n",
    "use crate::leaves::m11::f11;\n",
    "use crate::leaves::m12::f12;\n",
    "use crate::leaves::m13::f13;\n",
    "pub fn total() -> u64 {\n",
    "    f01() + f02() + f03() + f04() + f05() + f06() + f07() + f08() + f09() + f10() + f11() + f12() + f13()\n",
    "}\n",
);

#[cfg(test)]
const LEAVES_MOD: &str = concat!(
    "pub mod m01;\npub mod m02;\npub mod m03;\npub mod m04;\npub mod m05;\n",
    "pub mod m06;\npub mod m07;\npub mod m08;\npub mod m09;\npub mod m10;\n",
    "pub mod m11;\npub mod m12;\npub mod m13;\n",
);

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::path(
    "src/hub/orchestrator.rs",
    &[
        ("src/lib.rs", "pub mod hub;\npub mod leaves;\n"),
        ("src/hub/mod.rs", "pub mod orchestrator;\n"),
        ("src/hub/orchestrator.rs", HUB_SOURCE),
        ("src/leaves/mod.rs", LEAVES_MOD),
        ("src/leaves/m01.rs", "pub fn f01() -> u64 { 1 }\n"),
        ("src/leaves/m02.rs", "pub fn f02() -> u64 { 2 }\n"),
        ("src/leaves/m03.rs", "pub fn f03() -> u64 { 3 }\n"),
        ("src/leaves/m04.rs", "pub fn f04() -> u64 { 4 }\n"),
        ("src/leaves/m05.rs", "pub fn f05() -> u64 { 5 }\n"),
        ("src/leaves/m06.rs", "pub fn f06() -> u64 { 6 }\n"),
        ("src/leaves/m07.rs", "pub fn f07() -> u64 { 7 }\n"),
        ("src/leaves/m08.rs", "pub fn f08() -> u64 { 8 }\n"),
        ("src/leaves/m09.rs", "pub fn f09() -> u64 { 9 }\n"),
        ("src/leaves/m10.rs", "pub fn f10() -> u64 { 10 }\n"),
        ("src/leaves/m11.rs", "pub fn f11() -> u64 { 11 }\n"),
        ("src/leaves/m12.rs", "pub fn f12() -> u64 { 12 }\n"),
        ("src/leaves/m13.rs", "pub fn f13() -> u64 { 13 }\n"),
    ],
));
fn is_py_barrel(path: &str, sources: &Sources, cache: &mut FxHashMap<String, bool>) -> bool {
    if let Some(cached) = cache.get(path) {
        return *cached;
    }
    let result = sources.get(path).is_some_and(is_pure_barrel_source);
    cache.insert(path.to_string(), result);
    result
}
fn hub_finding(
    path: &str,
    ce: usize,
    base_ca: usize,
    init_imports: Option<&FxHashSet<String>>,
    sources: &Sources,
    barrels: &mut FxHashMap<String, bool>,
) -> Option<Finding> {
    let extra = init_imports.map_or(0, |imports| {
        imports
            .iter()
            .filter(|import| !is_py_barrel(import, sources, barrels))
            .count()
    });
    let ca = base_ca + extra;
    if ca < HUB_MIN_CA || ce as f64 / (ca + ce) as f64 <= HUB_MAX_INSTABILITY {
        return None;
    }
    Some(Finding::code(
        path,
        1,
        CHECK_ID,
        Severity::Warning,
        format!(
            "unstable hub ({ca} importers, {ce} internal imports); extract stable contracts into a leaf module with minimal dependencies"
        ),
    ))
}
fn fan_out_findings(path: &str, ce: usize, may_fan_out: bool) -> Vec<Finding> {
    if !may_fan_out {
        return Vec::new();
    }
    let severity = if ce > FAN_OUT_ERROR {
        Severity::Error
    } else {
        Severity::Warning
    };
    vec![Finding::code(
        path,
        1,
        CHECK_ID,
        severity,
        format!(
            "imports {ce} internal modules (target {FAN_OUT_WARN}, hard limit {FAN_OUT_ERROR}); split orchestration or introduce a facade"
        ),
    )]
}
pub fn module_findings(
    path: &str,
    efferent: &CouplingMap,
    afferent: &CouplingMap,
    init_afferent: &CouplingMap,
    sources: &Sources,
    barrels: &mut FxHashMap<String, bool>,
) -> Vec<Finding> {
    let empty = FxHashSet::default();
    let ce = efferent.get(path).unwrap_or(&empty).len();
    let base_ca = afferent.get(path).unwrap_or(&empty).len();
    let init_imports = init_afferent.get(path);
    let may_fan_out = ce > FAN_OUT_WARN;
    let ca_with_init = base_ca + init_imports.map_or(0, |imports| imports.len());
    let may_hub = ce >= HUB_MIN_CE && ca_with_init >= HUB_MIN_CA;
    if (!may_fan_out && !may_hub) || (path_name(path) == PYTHON_INIT && is_py_barrel(path, sources, barrels)) {
        return Vec::new();
    }
    let mut findings = fan_out_findings(path, ce, may_fan_out);
    if may_hub && let Some(finding) = hub_finding(path, ce, base_ca, init_imports, sources, barrels) {
        findings.push(finding);
    }
    findings
}
pub fn check_coupling_budgets(ctx: &PathCheckContext) -> Vec<Finding> {
    let mut tests = TestCache::default();
    let candidates = candidate_paths(ctx.files, &mut tests);
    if candidates.is_empty() {
        return Vec::new();
    }
    let graph = repository_import_graph_arc(ctx.files);
    let active: Vec<String> = candidates
        .into_iter()
        .filter(|path| graph.sources.contains_key(path))
        .collect();
    if active.is_empty() {
        return Vec::new();
    }
    let active_set: FxHashSet<String> = active.iter().cloned().collect();
    let (efferent, afferent, init_afferent) = coupling_sets(&graph.edges, &active_set, &mut tests);
    let mut barrels: FxHashMap<String, bool> = FxHashMap::default();
    let mut findings = Vec::new();
    for path in &active {
        findings.extend(module_findings(
            path,
            &efferent,
            &afferent,
            &init_afferent,
            &graph.sources,
            &mut barrels,
        ));
    }
    findings
}
