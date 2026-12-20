use self::definition::{CHECK_ID, CheckedDirs, FacadeCache, FacadeDir, PRIVATE_MESSAGE, Potential, dir_of};
use self::facades::FacadeContext;
use self::facades_dir::{DstInfo, dst_info, potential_facades};
use crate::checks::composition::architecture_a::common::TestCache;
use crate::checks::definitions::{Fact, FindingScope, PathCheck, PathCheckContext, SOURCE_LANGUAGES};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::files::paths::is_ancestor;
use crate::imports::edges::ImportEdge;
use crate::imports::repository::graph::repository_import_graph_arc;
use crate::imports::repository::session::ImportGraph;
use crate::reports::findings::{Finding, Severity};
use rustc_hash::FxHashMap;
use std::collections::BTreeMap;
mod definition;
#[cfg(test)]
mod facade_privacy_tests;
#[cfg(test)]
mod facade_tests;
mod facades;
mod facades_dir;
mod python_facades;
mod rust_facades;

pub const CHECK: PathCheck = PathCheck {
    languages: SOURCE_LANGUAGES,
    check_id: CHECK_ID,
    anchor: FindingScope::FileWithLine,
    facts: &[Fact::Graph],
    title: "Public Facade and Private Internal Boundaries",
    summary: concat!(
        "Cross-directory imports that bypass a directory's public facade (index.{ts,tsx,js,jsx} with exports, Python subpackage __init__.py re-exports in __all__, or Rust mod.rs/lib.rs pub use re-exports of private modules) ",
        "or import private modules (leading underscore files or internal/_internal directories). Tests are exempt."
    ),
    run: check_facade_boundaries,
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::path(
    "src/orders/caller.rs",
    &[
        ("src/lib.rs", "pub mod orders;\npub mod payments;\n"),
        ("src/payments/mod.rs", "mod secret;\npub use self::secret::charge;\n"),
        ("src/payments/secret.rs", "pub fn charge(v: u64) -> u64 { v }\n"),
        ("src/orders/mod.rs", "pub mod caller;\n"),
        (
            "src/orders/caller.rs",
            "use crate::payments::secret::charge;\npub fn pay(v: u64) -> u64 { charge(v) }\n",
        ),
    ],
));
#[derive(Default)]
struct EdgeCache {
    tests: TestCache,
    facades: FacadeCache,
    infos: FxHashMap<String, Option<DstInfo>>,
}
impl EdgeCache {
    fn info(&mut self, dst: &str, checked: &CheckedDirs, potential: &Potential) -> Option<&DstInfo> {
        if !self.infos.contains_key(dst) {
            let info = dst_info(dst, checked, &mut self.tests, potential, &mut self.facades);
            self.infos.insert(dst.to_string(), info);
        }
        self.infos.get(dst)?.as_ref()
    }
}
fn checked_sources(paths: &[String], graph: &ImportGraph, tests: &mut TestCache) -> CheckedDirs {
    let mut checked = CheckedDirs::default();
    for path in paths {
        if graph.sources.contains_key(path) && !tests.is_test(path) {
            checked.insert(path.clone(), dir_of(path));
        }
    }
    checked
}
fn edge_finding(
    edge: &ImportEdge,
    checked: &CheckedDirs,
    cache: &mut EdgeCache,
    context: &mut FacadeContext<'_>,
) -> Option<Finding> {
    let source_directory = checked.get(&edge.source)?;
    let double_slash = source_directory.contains("//") || source_directory.starts_with("./");
    if edge.source == edge.target {
        return None;
    }
    let info = cache.info(&edge.target, checked, &context.potential)?;
    if source_directory == &info.ddir {
        return None;
    }
    violation(edge, source_directory, info, context, double_slash)
}
pub fn check_facade_boundaries(ctx: &PathCheckContext) -> Vec<Finding> {
    let paths = ctx.files;
    if paths.is_empty() {
        return Vec::new();
    }
    let graph = repository_import_graph_arc(paths);
    let mut cache = EdgeCache::default();
    let checked = checked_sources(paths, &graph, &mut cache.tests);
    if checked.is_empty() {
        return Vec::new();
    }
    let potential = potential_facades(&graph.sources, &checked, &mut cache.tests);
    let mut context = FacadeContext::new(potential, &graph.sources, ctx.outcomes);
    let mut tagged: BTreeMap<(String, usize, String), Finding> = BTreeMap::new();
    for edge in graph.edges.iter().chain(&graph.rust_mod_edges) {
        if let Some(finding) = edge_finding(edge, &checked, &mut cache, &mut context) {
            tagged.insert((edge.source.clone(), edge.line, edge.target.clone()), finding);
        }
    }
    tagged.into_values().collect()
}
fn private_violation(edge: &ImportEdge) -> Finding {
    Finding::code(
        edge.source.clone(),
        edge.line,
        CHECK_ID,
        Severity::Error,
        PRIVATE_MESSAGE.replace("{}", &edge.target),
    )
}
fn bypass_finding(edge: &ImportEdge, facade: &str) -> Finding {
    Finding::code(
        edge.source.clone(),
        edge.line,
        CHECK_ID,
        Severity::Error,
        format!(
            "bypasses facade '{facade}' by importing internal module '{}'; import from the directory facade instead",
            edge.target
        ),
    )
}
fn covers_source(edge: &ImportEdge, source_dir: &str, covers: bool, facade: &FacadeDir) -> bool {
    let (directory, directory_slash, only) = facade;
    source_dir == directory
        || source_dir.starts_with(directory_slash)
        || &edge.target == only
        || (covers && is_ancestor(directory, source_dir))
}
fn facade_violation(
    edge: &ImportEdge,
    source_dir: &str,
    info: &DstInfo,
    context: &mut FacadeContext<'_>,
    covers: bool,
) -> Option<Finding> {
    for facade_dir in &info.cdirs {
        if covers_source(edge, source_dir, covers, facade_dir) {
            continue;
        }
        let key = (facade_dir.0.clone(), info.kind);
        let Some(facade) = context.resolve(&key) else {
            continue;
        };
        if edge.target == facade.0
            || context.uses_python(edge, &facade_dir.0, &facade.1)
            || context.uses_rust(edge, &facade_dir.0, &facade.1)
        {
            return None;
        }
        return Some(bypass_finding(edge, &facade.0));
    }
    None
}
fn violation(
    edge: &ImportEdge,
    source_dir: &str,
    info: &DstInfo,
    context: &mut FacadeContext<'_>,
    double_slash: bool,
) -> Option<Finding> {
    if let Some(owner) = &info.owner
        && source_dir != owner
        && !is_ancestor(owner, source_dir)
    {
        return Some(private_violation(edge));
    }
    facade_violation(edge, source_dir, info, context, info.double_slash || double_slash)
}
