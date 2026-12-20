use serde::Serialize;

use crate::cli::architecture::types::json_pretty;

use super::model::{ArchitectureMap, ContractSummary, HubMetric};

#[derive(Serialize)]
struct CountsDocument {
    production_files: usize,
    test_files: usize,
    directories: usize,
    edges: usize,
}

#[derive(Serialize)]
struct MapDocument<'a> {
    counts: CountsDocument,
    directory_layers: &'a [Vec<String>],
    top_hubs: &'a [HubMetric],
    cycles: &'a [Vec<String>],
    contract: &'a Option<ContractSummary>,
}

pub fn render_map_text(atlas: &ArchitectureMap) -> String {
    let mut lines = vec![
        "Architecture map".to_string(),
        format!(
            "counts: {} production files, {} test files, {} directories, {} edges",
            atlas.production_files, atlas.test_files, atlas.directories, atlas.edges
        ),
        String::new(),
    ];
    lines.extend(layer_lines(atlas));
    lines.extend(hub_lines(atlas));
    lines.extend(cycle_lines(atlas));
    lines.push(String::new());
    lines.extend(contract_lines(atlas.contract.as_ref()));
    let mut output = lines.join("\n");
    output.push('\n');
    output
}

pub fn render_atlas_text(atlas: &ArchitectureMap) -> String {
    render_map_text(atlas)
}

pub fn render_map_json(atlas: &ArchitectureMap) -> String {
    json_pretty(&MapDocument {
        counts: CountsDocument {
            production_files: atlas.production_files,
            test_files: atlas.test_files,
            directories: atlas.directories,
            edges: atlas.edges,
        },
        directory_layers: &atlas.directory_layers,
        top_hubs: &atlas.top_hubs,
        cycles: &atlas.cycles,
        contract: &atlas.contract,
    })
}

pub fn render_atlas_json(atlas: &ArchitectureMap) -> String {
    render_map_json(atlas)
}

fn layer_lines(atlas: &ArchitectureMap) -> Vec<String> {
    let header = if atlas.directory_layers.is_empty() {
        "Directory layers: none"
    } else {
        "Directory layers (top -> down):"
    };
    let rows = atlas
        .directory_layers
        .iter()
        .enumerate()
        .map(|(index, layer)| format!("  L{index}: {}", layer.join(", ")));
    terminated(header, rows)
}

fn hub_lines(atlas: &ArchitectureMap) -> Vec<String> {
    let header = if atlas.top_hubs.is_empty() {
        "Top hubs: none"
    } else {
        "Top hubs (highest fan-in):"
    };
    let rows = atlas
        .top_hubs
        .iter()
        .map(|hub| format!("  - {} (in: {}, out: {})", hub.path, hub.in_degree, hub.out_degree));
    terminated(header, rows)
}

fn cycle_lines(atlas: &ArchitectureMap) -> Vec<String> {
    let header = if atlas.cycles.is_empty() {
        "Directory cycles: none"
    } else {
        "Directory cycles:"
    };
    let mut lines = vec![header.to_string()];
    lines.extend(atlas.cycles.iter().map(|cycle| format!("  - {}", cycle.join(" <-> "))));
    lines
}

fn contract_lines(summary: Option<&ContractSummary>) -> Vec<String> {
    let Some(summary) = summary else {
        return vec!["Contract: none".to_string()];
    };
    let mut lines = vec![format!("Contract ({}):", summary.source)];
    for (key, values) in [
        ("layers", &summary.layers),
        ("service_dirs", &summary.service_dirs),
        ("isolated", &summary.isolated),
        ("exclude", &summary.exclude),
    ] {
        let separator = if key == "layers" { " -> " } else { ", " };
        if !values.is_empty() {
            lines.push(format!("  {key}: {}", values.join(separator)));
        }
    }
    lines.push(format!(
        "  boundaries: {}, forbidden_imports: {}",
        summary.boundaries, summary.forbidden_imports
    ));
    lines
}

fn terminated(header: &str, rows: impl Iterator<Item = String>) -> Vec<String> {
    let mut lines = vec![header.to_string()];
    lines.extend(rows);
    lines.push(String::new());
    lines
}
