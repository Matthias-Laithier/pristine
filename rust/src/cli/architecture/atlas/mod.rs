pub mod model;
pub mod render;

pub use model::{ArchitectureMap, ContractSummary, HubMetric, MapOptions, build_map, compute_hubs, contract_summary};
pub use render::{render_atlas_json, render_atlas_text, render_map_json, render_map_text};

use crate::cli::architecture::graph::load_safe_contract;
use crate::cli::architecture::paths::display_path;
use crate::cli::architecture::types::{ArchitectureBackend, CliOutput, EXIT_CLEAN, EXIT_USAGE};

pub fn run_map(options: &MapOptions, backend: &dyn ArchitectureBackend) -> CliOutput {
    let target = &options.path;
    if !target.is_dir() {
        let message = format!("pristine: not a directory: {}\n", display_path(target));
        return CliOutput::stderr(EXIT_USAGE, message);
    }
    let contract = match load_safe_contract(target) {
        Ok(contract) => contract,
        Err(error) => return CliOutput::stderr(EXIT_USAGE, format!("pristine: {}\n", error.message)),
    };
    let atlas = build_map(target, &contract, backend);
    let rendered = if options.json {
        render_map_json(&atlas)
    } else {
        render_map_text(&atlas)
    };
    CliOutput::stdout(EXIT_CLEAN, rendered)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::cli::architecture::test_support::write_atlas_sample;
    use crate::cli::architecture::test_support::{FakeBackend, TestDir, edge, layered_contract, strings};
    use crate::cli::architecture::types::{EXIT_CLEAN, EXIT_USAGE};

    fn sample_atlas() -> ArchitectureMap {
        let temp = TestDir::new();
        let (files, edges) = write_atlas_sample(&temp);
        build_map(temp.path(), &layered_contract(), &FakeBackend::new(files, edges))
    }

    #[test]
    fn builds_layers_hubs_cycles_and_counts() {
        let atlas = sample_atlas();
        let counts = (atlas.production_files, atlas.test_files, atlas.directories, atlas.edges);
        assert_eq!(counts, (5, 1, 5, 5));
        let layers = vec![
            strings(&["alpha", "api", "beta"]),
            strings(&["services"]),
            strings(&["domain"]),
        ];
        assert_eq!(atlas.directory_layers, layers);
        assert_eq!(atlas.cycles, vec![strings(&["alpha", "beta"])]);
        let hub = HubMetric {
            path: "domain/model.py".to_string(),
            in_degree: 2,
            out_degree: 0,
        };
        assert_eq!(atlas.top_hubs[0], hub);
    }

    #[test]
    fn summarizes_the_declared_contract() {
        let atlas = sample_atlas();
        let contract = atlas.contract.expect("contract summary");
        assert_eq!(contract.source, "pristine.toml");
        assert_eq!(contract.layers, strings(&["api", "services", "domain"]));
        assert_eq!((contract.boundaries, contract.forbidden_imports), (0, 0));
    }

    #[test]
    fn hub_ranking_deduplicates_edges_and_limits_to_ten() {
        let files = (0..12).map(|index| format!("hub{index}.py")).collect::<Vec<_>>();
        let edges = files
            .iter()
            .enumerate()
            .flat_map(|(index, target)| {
                let source = format!("source{index}.py");
                [edge(&source, target), edge(&source, target)]
            })
            .collect::<Vec<_>>();
        let hubs = compute_hubs(&files, &edges);
        assert_eq!(hubs.len(), 10);
        assert!(hubs.iter().all(|hub| hub.in_degree == 1));
    }

    #[test]
    fn renders_empty_atlas_verbatim() {
        let atlas = ArchitectureMap::default();
        let text = concat!(
            "Architecture map\n",
            "counts: 0 production files, 0 test files, 0 directories, 0 edges\n\n",
            "Directory layers: none\n\n",
            "Top hubs: none\n\n",
            "Directory cycles: none\n\n",
            "Contract: none\n"
        );
        assert_eq!(render_atlas_text(&atlas), text);
        let json = concat!(
            "{\n  \"counts\": {\n    \"production_files\": 0,\n",
            "    \"test_files\": 0,\n    \"directories\": 0,\n    \"edges\": 0\n  },\n",
            "  \"directory_layers\": [],\n  \"top_hubs\": [],\n",
            "  \"cycles\": [],\n  \"contract\": null\n}\n"
        );
        assert_eq!(render_atlas_json(&atlas), json);
    }

    #[test]
    fn renders_populated_atlas_sections() {
        let atlas = sample_atlas();
        let text = render_map_text(&atlas);
        for needle in [
            "Directory layers (top -> down):",
            "domain/model.py (in: 2, out: 0)",
            "alpha <-> beta",
            "layers: api -> services -> domain",
        ] {
            assert!(text.contains(needle), "{needle}");
        }
        let json = render_map_json(&atlas);
        assert!(json.starts_with("{\n  \"counts\": {\n    \"production_files\": 5,"));
        assert!(json.contains("\"contract\": {\n    \"source\": \"pristine.toml\""));
    }

    #[test]
    fn map_entry_renders_json_for_a_valid_contract() {
        let temp = TestDir::new();
        let (files, edges) = write_atlas_sample(&temp);
        temp.write("pristine.toml", "layers = [\"api\", \"services\", \"domain\"]\n");
        let path = temp.path().to_path_buf();
        let output = run_map(&MapOptions { path, json: true }, &FakeBackend::new(files, edges));
        assert_eq!(output.exit_code, EXIT_CLEAN, "{}", output.stderr);
        assert!(output.stderr.is_empty());
        let document: serde_json::Value = serde_json::from_str(&output.stdout).expect("map JSON");
        assert_eq!(document["counts"]["production_files"], 5);
        let layers = serde_json::json!(["api", "services", "domain"]);
        assert_eq!(document["contract"]["layers"], layers);
        assert_eq!(document["cycles"], serde_json::json!([["alpha", "beta"]]));
    }

    #[test]
    fn map_entry_rejects_missing_directories() {
        let path = PathBuf::from("definitely-not-a-pristine-directory");
        let output = run_map(
            &MapOptions { path, json: false },
            &FakeBackend::new(Vec::new(), Vec::new()),
        );
        assert_eq!(output.exit_code, EXIT_USAGE);
        let expected = "pristine: not a directory: definitely-not-a-pristine-directory\n";
        assert_eq!(output.stderr, expected);
    }

    #[test]
    fn map_entry_reports_contract_errors() {
        let temp = TestDir::new();
        temp.write("pristine.toml", "unknown = true\n");
        let path = temp.path().to_path_buf();
        let output = run_map(
            &MapOptions { path, json: true },
            &FakeBackend::new(Vec::new(), Vec::new()),
        );
        assert_eq!(output.exit_code, EXIT_USAGE);
        assert!(output.stdout.is_empty());
        assert_eq!(output.stderr, "pristine: unknown key in pristine contract: unknown\n");
    }
}
