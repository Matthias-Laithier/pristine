pub mod atlas;
pub mod contract;
pub mod graph;
pub mod impact;

mod layers;
mod paths;
pub mod types;

#[cfg(test)]
#[path = "test_support.rs"]
mod test_support;

pub use atlas::{
    ArchitectureMap, ContractSummary, HubMetric, MapOptions, build_map, compute_hubs, contract_summary,
    render_atlas_json, render_atlas_text, render_map_json, render_map_text, run_map,
};
pub use contract::{
    InferredContract, InitOptions, detect_excludes, detect_isolated, detect_service_dirs, infer_contract, infer_layers,
    render_contract_toml, run_init, write_contract,
};
pub use graph::{
    contract_exclude_patterns, directory_graph, is_ancestor_dir, load_safe_contract, reverse_adjacency,
    reverse_closure, scoped_graph,
};
pub use impact::{
    ImpactOptions, ImpactReport, compute_impact, exceeds_blast_radius, is_global_impact_path, render_impact_json,
    render_impact_text, run_impact, run_impact_with_graph,
};
pub use layers::condensed_layers;
pub use paths::{scope_relative, workspace_root};
pub use types::{
    ArchitectureBackend, CliOutput, DependencyGraph, EXIT_CLEAN, EXIT_THRESHOLD_EXCEEDED, EXIT_UNRESOLVED, EXIT_USAGE,
    ImportEdge, ImportGraph, ScopedGraph,
};

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::path::Path;

    use super::*;
    use crate::cli::architecture::paths::{display_path, posix_name, posix_parent, posix_parts};
    use crate::cli::architecture::test_support::{edge, strings};
    use crate::files::path_roles::{is_test_folder, is_test_path};

    fn sample_graph() -> (Vec<String>, Vec<ImportEdge>) {
        (
            strings(&[
                "api/routes.py",
                "services/user.py",
                "domain/model.py",
                "alpha/one.py",
                "beta/two.py",
            ]),
            vec![
                edge("api/routes.py", "services/user.py"),
                edge("api/routes.py", "domain/model.py"),
                edge("services/user.py", "domain/model.py"),
                edge("alpha/one.py", "beta/two.py"),
                edge("beta/two.py", "alpha/one.py"),
            ],
        )
    }

    #[test]
    fn reverse_closure_ignores_self_edges_and_includes_all_importers() {
        let edges = vec![
            edge("api.py", "service.py"),
            edge("service.py", "core.py"),
            edge("core.py", "core.py"),
            edge("test_api.py", "api.py"),
        ];
        let reverse = reverse_adjacency(&edges);
        let closure: Vec<String> = reverse_closure(&strings(&["core.py"]), &reverse).into_iter().collect();
        assert_eq!(closure, strings(&["api.py", "core.py", "service.py", "test_api.py"]));
        let self_edges = reverse_adjacency(&[edge("a.py", "b.py"), edge("b.py", "b.py")]);
        assert_eq!(self_edges.len(), 1);
        assert_eq!(self_edges["b.py"], BTreeSet::from(["a.py".to_string()]));
    }

    #[test]
    fn posix_helpers_match_pure_path_behavior() {
        for (path, parent) in [
            ("a.py", "."),
            ("a/b.py", "a"),
            ("a//b.py", "a"),
            ("a/./b.py", "a"),
            ("/a/b.py", "/a"),
            ("/a", "/"),
        ] {
            assert_eq!(posix_parent(path), parent, "{path}");
        }
        assert_eq!(posix_name("a/b.py"), "b.py");
        assert_eq!(posix_name("a/b/"), "b");
        assert_eq!(posix_parts("."), Vec::<&str>::new());
        assert_eq!(posix_parts("a/../b"), ["a", "..", "b"]);
        for (path, displayed) in [
            ("./", "."),
            ("a//b/", "a/b"),
            ("", "."),
            ("/", "/"),
            ("//", "//"),
            ("a/../b", "a/../b"),
        ] {
            assert_eq!(display_path(Path::new(path)), displayed, "{path}");
        }
    }

    #[test]
    fn recognizes_test_files_folders_and_support_material() {
        for path in [
            "tests/test_model.py",
            "pkg/test_model.py",
            "pkg/model_test.py",
            "src/model.test.ts",
            "src/model.spec.jsx",
            "src/model.cy.mjs",
            "__tests__/model.js",
            "testdata/model.py",
            "conftest.py",
            "pkg/conftest.py",
        ] {
            assert!(is_test_path(path), "{path}");
        }
        for path in ["src/model.py", "src/latest.py", "src/contest.py", "src/test"] {
            assert!(!is_test_path(path), "{path}");
        }
        assert!(is_test_folder("my-tests"));
        assert!(is_test_folder("e2e"));
        assert!(!is_test_folder("latest"));
    }

    #[test]
    fn directory_graph_skips_self_and_ancestor_edges() {
        let files = strings(&["a/one.py", "a/b/two.py", "c/three.py"]);
        let edges = vec![
            edge("a/one.py", "a/b/two.py"),
            edge("a/one.py", "a/one.py"),
            edge("c/three.py", "a/one.py"),
            edge("c/three.py", "a/one.py"),
        ];
        let graph = directory_graph(&files, &edges);
        assert_eq!(graph["a"], Vec::<String>::new());
        assert_eq!(graph["a/b"], Vec::<String>::new());
        assert_eq!(graph["c"], strings(&["a"]));
    }

    #[test]
    fn condenses_cycles_and_computes_topological_layers() {
        let (files, edges) = sample_graph();
        let (layers, cycles) = condensed_layers(&directory_graph(&files, &edges));
        let expected = vec![
            strings(&["alpha", "api", "beta"]),
            strings(&["services"]),
            strings(&["domain"]),
        ];
        assert_eq!(layers, expected);
        assert_eq!(cycles, vec![strings(&["alpha", "beta"])]);
        assert_eq!(condensed_layers(&DependencyGraph::new()), (Vec::new(), Vec::new()));
    }

    #[test]
    fn ancestor_detection_uses_path_components() {
        assert!(is_ancestor_dir("a", "a/b"));
        assert!(is_ancestor_dir(".", "a"));
        assert!(!is_ancestor_dir("a", "ab/c"));
        assert!(!is_ancestor_dir("a/b", "a"));
        assert!(!is_ancestor_dir("a", "a"));
    }
}
