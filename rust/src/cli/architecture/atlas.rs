use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::contract::Contract;

use super::graph::{
    ArchitectureBackend, ImportEdge, ScopedGraph, condensed_layers, contract_exclude_patterns, directory_graph,
    load_safe_contract, scoped_graph,
};
use super::paths::display_path;
use super::{CliOutput, EXIT_CLEAN, EXIT_USAGE, json_pretty};

const TOP_HUB_LIMIT: usize = 10;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct HubMetric {
    pub path: String,
    pub in_degree: usize,
    pub out_degree: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ContractSummary {
    pub source: String,
    pub exclude: Vec<String>,
    pub service_dirs: Vec<String>,
    pub layers: Vec<String>,
    pub isolated: Vec<String>,
    pub boundaries: usize,
    pub forbidden_imports: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ArchitectureMap {
    pub production_files: usize,
    pub test_files: usize,
    pub directories: usize,
    pub edges: usize,
    pub directory_layers: Vec<Vec<String>>,
    pub top_hubs: Vec<HubMetric>,
    pub cycles: Vec<Vec<String>>,
    pub contract: Option<ContractSummary>,
}

#[derive(Debug, Clone)]
pub struct MapOptions {
    pub path: PathBuf,
    pub json: bool,
}

impl Default for MapOptions {
    fn default() -> Self {
        Self {
            path: PathBuf::from("."),
            json: false,
        }
    }
}

pub fn compute_hubs(prod_files: &[String], prod_edges: &[ImportEdge]) -> Vec<HubMetric> {
    let pairs: BTreeSet<(String, String)> = prod_edges
        .iter()
        .map(|edge| (edge.source.clone(), edge.target.clone()))
        .collect();
    let mut in_degree: BTreeMap<String, usize> = BTreeMap::new();
    let mut out_degree: BTreeMap<String, usize> = BTreeMap::new();
    for (source, target) in pairs {
        *out_degree.entry(source).or_default() += 1;
        *in_degree.entry(target).or_default() += 1;
    }
    let mut ranked: Vec<&String> = prod_files
        .iter()
        .filter(|path| in_degree.get(*path).copied().unwrap_or(0) > 0)
        .collect();
    ranked.sort_by(|first, second| {
        let first_in = in_degree.get(*first).copied().unwrap_or(0);
        let second_in = in_degree.get(*second).copied().unwrap_or(0);
        let first_out = out_degree.get(*first).copied().unwrap_or(0);
        let second_out = out_degree.get(*second).copied().unwrap_or(0);
        second_in
            .cmp(&first_in)
            .then_with(|| second_out.cmp(&first_out))
            .then_with(|| first.cmp(second))
    });
    ranked
        .into_iter()
        .take(TOP_HUB_LIMIT)
        .map(|path| HubMetric {
            path: path.clone(),
            in_degree: in_degree.get(path).copied().unwrap_or(0),
            out_degree: out_degree.get(path).copied().unwrap_or(0),
        })
        .collect()
}

pub fn contract_summary(contract: &Contract) -> Option<ContractSummary> {
    let source = contract.source_path.clone()?;
    Some(ContractSummary {
        source,
        exclude: contract.exclude.clone(),
        service_dirs: contract.service_dirs.clone(),
        layers: contract.layers.clone(),
        isolated: contract.isolated.clone(),
        boundaries: contract.boundaries.len(),
        forbidden_imports: contract.forbidden_imports.len(),
    })
}

fn atlas_from_scoped(scoped: ScopedGraph, contract: &Contract) -> ArchitectureMap {
    let directory_graph = directory_graph(&scoped.prod_files, &scoped.prod_edges);
    let (directory_layers, cycles) = condensed_layers(&directory_graph);
    ArchitectureMap {
        production_files: scoped.prod_files.len(),
        test_files: scoped.test_files.len(),
        directories: directory_graph.len(),
        edges: scoped.prod_edges.len(),
        directory_layers,
        top_hubs: compute_hubs(&scoped.prod_files, &scoped.prod_edges),
        cycles,
        contract: contract_summary(contract),
    }
}

pub fn build_map(target: &Path, contract: &Contract, backend: &dyn ArchitectureBackend) -> ArchitectureMap {
    let excludes = contract_exclude_patterns(Some(contract));
    let scoped = scoped_graph(target, &excludes, backend);
    atlas_from_scoped(scoped, contract)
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
        if values.is_empty() {
            continue;
        }
        let separator = if key == "layers" { " -> " } else { ", " };
        lines.push(format!("  {key}: {}", values.join(separator)));
    }
    lines.push(format!(
        "  boundaries: {}, forbidden_imports: {}",
        summary.boundaries, summary.forbidden_imports
    ));
    lines
}

pub fn render_map_text(atlas: &ArchitectureMap) -> String {
    let mut lines = vec![
        "Architecture map".to_string(),
        format!(
            "counts: {} production files, {} test files, {} directories, {} edges",
            atlas.production_files, atlas.test_files, atlas.directories, atlas.edges
        ),
        String::new(),
        if atlas.directory_layers.is_empty() {
            "Directory layers: none".to_string()
        } else {
            "Directory layers (top -> down):".to_string()
        },
    ];
    lines.extend(
        atlas
            .directory_layers
            .iter()
            .enumerate()
            .map(|(index, layer)| format!("  L{index}: {}", layer.join(", "))),
    );
    lines.push(String::new());
    lines.push(if atlas.top_hubs.is_empty() {
        "Top hubs: none".to_string()
    } else {
        "Top hubs (highest fan-in):".to_string()
    });
    lines.extend(
        atlas
            .top_hubs
            .iter()
            .map(|hub| format!("  - {} (in: {}, out: {})", hub.path, hub.in_degree, hub.out_degree)),
    );
    lines.push(String::new());
    lines.push(if atlas.cycles.is_empty() {
        "Directory cycles: none".to_string()
    } else {
        "Directory cycles:".to_string()
    });
    lines.extend(atlas.cycles.iter().map(|cycle| format!("  - {}", cycle.join(" <-> "))));
    lines.push(String::new());
    lines.extend(contract_lines(atlas.contract.as_ref()));
    let mut output = lines.join("\n");
    output.push('\n');
    output
}

pub fn render_atlas_text(atlas: &ArchitectureMap) -> String {
    render_map_text(atlas)
}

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

pub fn run_map(options: &MapOptions, backend: &dyn ArchitectureBackend) -> CliOutput {
    let target = &options.path;
    if !target.is_dir() {
        return CliOutput::stderr(
            EXIT_USAGE,
            format!("pristine: not a directory: {}\n", display_path(target)),
        );
    }
    let contract = match load_safe_contract(target) {
        Ok(contract) => contract,
        Err(error) => {
            return CliOutput::stderr(EXIT_USAGE, format!("pristine: {}\n", error.message));
        }
    };
    let atlas = build_map(target, &contract, backend);
    CliOutput::stdout(
        EXIT_CLEAN,
        if options.json {
            render_map_json(&atlas)
        } else {
            render_map_text(&atlas)
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::architecture::test_support::{FakeBackend, TestDir, edge, strings};

    fn write_sample(temp: &TestDir) -> (Vec<String>, Vec<ImportEdge>) {
        let files = [
            "api/routes.py",
            "services/user.py",
            "domain/model.py",
            "alpha/one.py",
            "beta/two.py",
            "tests/test_model.py",
        ];
        for file in files {
            temp.write(file, "VALUE = 1\n");
        }
        let files = files.iter().map(|file| temp.absolute(file)).collect::<Vec<_>>();
        let edges = vec![
            edge(&temp.absolute("api/routes.py"), &temp.absolute("services/user.py")),
            edge(&temp.absolute("api/routes.py"), &temp.absolute("domain/model.py")),
            edge(&temp.absolute("services/user.py"), &temp.absolute("domain/model.py")),
            edge(&temp.absolute("alpha/one.py"), &temp.absolute("beta/two.py")),
            edge(&temp.absolute("beta/two.py"), &temp.absolute("alpha/one.py")),
            edge(&temp.absolute("tests/test_model.py"), &temp.absolute("domain/model.py")),
        ];
        (files, edges)
    }

    #[test]
    fn builds_layers_hubs_cycles_counts_and_contract() {
        let temp = TestDir::new();
        let (files, edges) = write_sample(&temp);
        let backend = FakeBackend::new(files, edges);
        let contract = Contract {
            source_path: Some("pristine.toml".to_string()),
            layers: strings(&["api", "services", "domain"]),
            ..Contract::default()
        };
        let atlas = build_map(temp.path(), &contract, &backend);
        assert_eq!(atlas.production_files, 5);
        assert_eq!(atlas.test_files, 1);
        assert_eq!(atlas.directories, 5);
        assert_eq!(atlas.edges, 5);
        assert_eq!(
            atlas.directory_layers,
            vec![
                strings(&["alpha", "api", "beta"]),
                strings(&["services"]),
                strings(&["domain"])
            ]
        );
        assert_eq!(atlas.cycles, vec![strings(&["alpha", "beta"])]);
        assert_eq!(
            atlas.top_hubs[0],
            HubMetric {
                path: "domain/model.py".to_string(),
                in_degree: 2,
                out_degree: 0,
            }
        );
        assert_eq!(
            atlas.contract.as_ref().expect("contract").layers,
            strings(&["api", "services", "domain"])
        );

        let text = render_map_text(&atlas);
        assert!(text.contains("Directory layers (top -> down):"));
        assert!(text.contains("domain/model.py (in: 2, out: 0)"));
        assert!(text.contains("alpha <-> beta"));
        assert!(text.contains("layers: api -> services -> domain"));
        let json = render_map_json(&atlas);
        assert!(json.starts_with("{\n  \"counts\": {\n    \"production_files\": 5,"));
        assert!(json.contains("\"contract\": {\n    \"source\": \"pristine.toml\""));
    }

    #[test]
    fn renders_empty_atlas_verbatim() {
        let atlas = ArchitectureMap::default();
        assert_eq!(
            render_atlas_text(&atlas),
            "Architecture map\ncounts: 0 production files, 0 test files, 0 directories, 0 edges\n\nDirectory layers: none\n\nTop hubs: none\n\nDirectory cycles: none\n\nContract: none\n"
        );
        assert_eq!(
            render_atlas_json(&atlas),
            "{\n  \"counts\": {\n    \"production_files\": 0,\n    \"test_files\": 0,\n    \"directories\": 0,\n    \"edges\": 0\n  },\n  \"directory_layers\": [],\n  \"top_hubs\": [],\n  \"cycles\": [],\n  \"contract\": null\n}\n"
        );
    }

    #[test]
    fn hub_ranking_deduplicates_edges_and_limits_to_ten() {
        let files = (0..12).map(|index| format!("hub{index}.py")).collect::<Vec<_>>();
        let mut edges = Vec::new();
        for (index, target) in files.iter().enumerate() {
            let source = format!("source{index}.py");
            edges.push(edge(&source, target));
            edges.push(edge(&source, target));
        }
        let hubs = compute_hubs(&files, &edges);
        assert_eq!(hubs.len(), 10);
        assert!(hubs.iter().all(|hub| hub.in_degree == 1));
    }

    #[test]
    fn map_entry_renders_json_for_a_valid_contract() {
        let temp = TestDir::new();
        let (files, edges) = write_sample(&temp);
        temp.write("pristine.toml", "layers = [\"api\", \"services\", \"domain\"]\n");
        let backend = FakeBackend::new(files, edges);
        let output = run_map(
            &MapOptions {
                path: temp.path().to_path_buf(),
                json: true,
            },
            &backend,
        );
        assert_eq!(output.exit_code, EXIT_CLEAN, "{}", output.stderr);
        assert!(output.stderr.is_empty());
        let document: serde_json::Value = serde_json::from_str(&output.stdout).expect("map JSON");
        assert_eq!(document["counts"]["production_files"], 5);
        assert_eq!(
            document["contract"]["layers"],
            serde_json::json!(["api", "services", "domain"])
        );
        assert_eq!(document["cycles"], serde_json::json!([["alpha", "beta"]]));
    }

    #[test]
    fn map_entry_rejects_missing_directories_and_contract_errors() {
        let backend = FakeBackend::new(Vec::new(), Vec::new());
        let output = run_map(
            &MapOptions {
                path: PathBuf::from("definitely-not-a-pristine-directory"),
                json: false,
            },
            &backend,
        );
        assert_eq!(output.exit_code, EXIT_USAGE);
        assert_eq!(
            output.stderr,
            "pristine: not a directory: definitely-not-a-pristine-directory\n"
        );

        let temp = TestDir::new();
        temp.write("pristine.toml", "unknown = true\n");
        let output = run_map(
            &MapOptions {
                path: temp.path().to_path_buf(),
                json: true,
            },
            &backend,
        );
        assert_eq!(output.exit_code, EXIT_USAGE);
        assert!(output.stdout.is_empty());
        assert_eq!(output.stderr, "pristine: unknown key in pristine contract: unknown\n");
    }
}
