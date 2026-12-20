pub mod model;
pub mod run;

pub use model::{ImpactOptions, ImpactReport, compute_impact, exceeds_blast_radius, is_global_impact_path};
pub use run::{render_impact_json, render_impact_text, run_impact, run_impact_with_graph};

#[cfg(test)]
#[path = "model_tests.rs"]
mod model_tests;

#[cfg(test)]
#[path = "run_tests.rs"]
mod run_tests;
