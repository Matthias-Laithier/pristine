mod candidates;

use rustc_hash::FxHashMap;

use crate::checks::core::placement::cohesion::module::input::raw_incoming_edges;
use crate::checks::definitions::{Fact, FindingScope, PathCheck, PathCheckContext, SOURCE_LANGUAGES};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::imports::edges::cwd_realpath;
use crate::imports::repository::graph::build_import_graph_arc_at;
use crate::reports::findings::Finding;

use candidates::{candidate_findings, checked_paths, collect_pre_candidates, filter_candidates, load_needed_facts};

const CHECK_ID: &str = "STR-19";

pub const CHECK: PathCheck = PathCheck {
    languages: SOURCE_LANGUAGES,
    check_id: CHECK_ID,
    anchor: FindingScope::FileWithLine,
    facts: &[Fact::Imports, Fact::Cohesion],
    title: "Mixed-Concern Modules",
    summary: concat!(
        "Production modules with 4+ public top-level symbols whose intra-file and co-import graph splits into ",
        "2+ multi-symbol clusters consumed by disjoint directories (warning for 2 groups, error for 3+)."
    ),
    run: check_module_cohesion,
};

#[cfg(test)]
const RUST_MIXED_MODULE: &str = concat!(
    "pub fn price_order(v: u64) -> u64 { v + 1 }\n",
    "pub fn bill_order(v: u64) -> u64 { price_order(v) + 2 }\n",
    "pub fn pack_parcel(v: u64) -> u64 { v + 3 }\n",
    "pub fn ship_parcel(v: u64) -> u64 { pack_parcel(v) + 4 }\n",
);

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::path(
    "src/shared/mixed.rs",
    &[
        ("src/lib.rs", "pub mod orders;\npub mod shared;\npub mod shipping;\n"),
        ("src/shared/mod.rs", "pub mod mixed;\n"),
        ("src/shared/mixed.rs", RUST_MIXED_MODULE),
        ("src/orders/mod.rs", "pub mod run;\n"),
        (
            "src/orders/run.rs",
            concat!(
                "use crate::shared::mixed::{bill_order, price_order};\n",
                "pub fn execute(v: u64) -> u64 { bill_order(price_order(v)) }\n",
            ),
        ),
        ("src/shipping/mod.rs", "pub mod run;\n"),
        (
            "src/shipping/run.rs",
            concat!(
                "use crate::shared::mixed::{pack_parcel, ship_parcel};\n",
                "pub fn dispatch(v: u64) -> u64 { ship_parcel(pack_parcel(v)) }\n",
            ),
        ),
    ],
));

pub(crate) fn check_module_cohesion_at(ctx: &PathCheckContext, base: &str) -> Vec<Finding> {
    let targets = checked_paths(ctx);
    if targets.is_empty() {
        return Vec::new();
    }
    let graph = build_import_graph_arc_at(ctx.files, base);
    let raw = raw_incoming_edges(&graph.sources, &graph.edges, &targets);
    if raw.is_empty() {
        return Vec::new();
    }
    let pre = collect_pre_candidates(ctx, &graph, raw);
    if pre.is_empty() {
        return Vec::new();
    }
    let mut facts = FxHashMap::default();
    let (candidates, dirs) = filter_candidates(ctx, &graph, pre, &mut facts);
    if candidates.is_empty() {
        return Vec::new();
    }
    load_needed_facts(ctx, &graph, &candidates, &mut facts);
    candidate_findings(ctx, &graph, &candidates, &facts, &dirs)
}

pub(crate) fn check_module_cohesion(ctx: &PathCheckContext) -> Vec<Finding> {
    check_module_cohesion_at(ctx, &cwd_realpath())
}

#[cfg(test)]
mod rust_tests;
#[cfg(test)]
mod tests;
