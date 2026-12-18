use self::coupling::{
    CHECK_ID, CouplingMap, FAN_OUT_ERROR, FAN_OUT_WARN, HUB_MAX_INSTABILITY, HUB_MIN_CA, HUB_MIN_CE, PYTHON_INIT,
    SUMMARY, candidate_paths, coupling_sets,
};
use super::common::{Sources, TestCache, path_name};
use crate::checks::definitions::{PathCheck, PathCheckContext};
use crate::imports::barrels::is_pure_barrel_source;
use crate::imports::repository::graph::repository_import_graph_arc;
use crate::reports::findings::{Finding, Severity};
use rustc_hash::{FxHashMap, FxHashSet};
mod coupling;
#[cfg(test)]
mod tests;
pub const CHECK: PathCheck = PathCheck {
    check_id: CHECK_ID,
    title: "Module Fan-Out and Unstable Hubs",
    summary: SUMMARY,
    run: check_coupling_budgets,
};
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
