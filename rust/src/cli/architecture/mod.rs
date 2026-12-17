use std::fmt::Write as _;

use serde::Serialize;

pub mod atlas;
pub mod contract_inference;
pub mod graph;
pub mod impact;
pub mod init_contract;
mod paths;
#[cfg(test)]
mod test_support;

pub use atlas::{
    ArchitectureMap, ContractSummary, HubMetric, MapOptions, build_map, compute_hubs, contract_summary,
    render_atlas_json, render_atlas_text, render_map_json, render_map_text, run_map,
};
pub use contract_inference::{
    InferredContract, detect_excludes, detect_isolated, detect_service_dirs, infer_contract, infer_layers,
};
pub use graph::{
    ArchitectureBackend, DependencyGraph, ImportEdge, ImportGraph, ScopedGraph, condensed_layers,
    contract_exclude_patterns, directory_graph, is_ancestor_dir, load_safe_contract, reverse_adjacency,
    reverse_closure, scope_relative, scoped_graph, workspace_root,
};
pub use impact::{
    ImpactOptions, ImpactReport, compute_impact, exceeds_blast_radius, is_global_impact_path, render_impact_json,
    render_impact_text, run_impact, run_impact_with_graph,
};
pub use init_contract::{InitOptions, render_contract_toml, run_init, write_contract};

pub const EXIT_CLEAN: i32 = 0;
pub const EXIT_THRESHOLD_EXCEEDED: i32 = 1;
pub const EXIT_USAGE: i32 = 2;
pub const EXIT_UNRESOLVED: i32 = 3;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliOutput {
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
}

impl CliOutput {
    pub fn stdout(exit_code: i32, stdout: String) -> Self {
        Self {
            exit_code,
            stdout,
            stderr: String::new(),
        }
    }

    pub fn stderr(exit_code: i32, stderr: String) -> Self {
        Self {
            exit_code,
            stdout: String::new(),
            stderr,
        }
    }
}

fn escape_non_ascii(rendered: &str) -> String {
    let mut output = String::with_capacity(rendered.len());
    for character in rendered.chars() {
        if character.is_ascii() && character != '\u{7f}' {
            output.push(character);
        } else {
            let code = character as u32;
            if code <= 0xffff {
                let _ = write!(output, "\\u{code:04x}");
            } else {
                let adjusted = code - 0x1_0000;
                let high = 0xd800 + (adjusted >> 10);
                let low = 0xdc00 + (adjusted & 0x3ff);
                let _ = write!(output, "\\u{high:04x}\\u{low:04x}");
            }
        }
    }
    output
}

pub(crate) fn json_pretty<T: Serialize>(value: &T) -> String {
    let rendered = serde_json::to_string_pretty(value).expect("architecture JSON serialization cannot fail");
    let mut output = escape_non_ascii(&rendered);
    output.push('\n');
    output
}

pub(crate) fn json_string(value: &str) -> String {
    let rendered = serde_json::to_string(value).expect("string JSON serialization cannot fail");
    escape_non_ascii(&rendered)
}
