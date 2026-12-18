use rustc_hash::FxHashMap;
use std::path::PathBuf;

use super::{TempDir, rust_import};
use crate::imports::edges::{ImportEdge, SourceFile};
use crate::imports::python_statements::PythonImport;
use crate::imports::repository::graph::{
    build_import_graph_arc_at, build_import_graph_at, enter_shared_graph_session, graph_suffixes_for,
    seed_worker_imports, seed_worker_rust_imports,
};
use crate::imports::repository::session::ImportGraph;
use crate::imports::rust_imports::{
    RustImport, external_crates_in_imports, extract_rust_imports, read_rust_edges, read_rust_split_edges,
};
use crate::syntax::{Language, parse_tree};

struct Restore(PathBuf);

impl Drop for Restore {
    fn drop(&mut self) {
        let _ = std::env::set_current_dir(&self.0);
    }
}

fn assert_mod_edge(graph: &ImportGraph, source: &str, target: &str, line: usize) {
    assert!(graph.rust_mod_edges.contains(&ImportEdge::new(source, target, line)));
}

#[test]
fn arc_graph_builds_split_edges_and_scoped_suffixes() {
    let repo = TempDir::new_repo("edges");
    repo.write("app/main.py", "import pkg.helper\n");
    repo.write("pkg/__init__.py", "");
    repo.write("pkg/helper.py", "value = 1\n");
    repo.write("src/app.ts", "import './util';\n");
    repo.write("src/util.ts", "export const u = 1;\n");
    repo.write("src/lib.rs", "mod rust_util;\n");
    repo.write("src/rust_util.rs", "pub fn util() {}\n");
    let graph = build_import_graph_arc_at(&[String::from(".")], &repo.path());
    assert!(
        graph
            .edges
            .contains(&ImportEdge::new("app/main.py", "pkg/helper.py", 1))
    );
    assert!(graph.edges.contains(&ImportEdge::new("src/app.ts", "src/util.ts", 1)));
    assert!(
        !graph
            .edges
            .contains(&ImportEdge::new("src/lib.rs", "src/rust_util.rs", 1))
    );
    assert_mod_edge(&graph, "src/lib.rs", "src/rust_util.rs", 1);
    assert!(graph.sources.contains_key("app/main.py"));
    let rust = vec!["src/lib.rs".to_string()];
    let python = vec!["src/app.py".to_string()];
    assert_eq!(graph_suffixes_for(&rust), vec![".rs"]);
    assert!(!graph_suffixes_for(&python).contains(&".rs"));
    assert!(graph_suffixes_for(&[String::from(".")]).contains(&".rs"));
}

fn seed_graph_imports() {
    seed_worker_imports(
        FxHashMap::from_iter([
            ("orders.py".to_string(), vec![PythonImport::bare(9, 0, "invoices")]),
            ("invoices.py".to_string(), vec![PythonImport::bare(3, 0, "orders")]),
        ]),
        FxHashMap::default(),
    );
    seed_worker_rust_imports(FxHashMap::from_iter([
        ("src/lib.rs".to_string(), vec![rust_import(7, "rust_util", true, false)]),
        ("src/rust_util.rs".to_string(), Vec::new()),
    ]));
}

#[test]
fn seeded_worker_imports_skip_reads_and_parsing() {
    let repo = TempDir::new_repo("seeded");
    repo.write("orders.py", "value = 1\n");
    repo.write("invoices.py", "value = 1\n");
    repo.write("src/lib.rs", "mod not_seeded;\n");
    repo.write("src/rust_util.rs", "pub fn util() {}\n");
    let current = repo.path();
    let _cwd_lock = crate::TEST_CWD_LOCK.lock().unwrap_or_else(|error| error.into_inner());
    let previous = std::env::current_dir().expect("current directory");
    std::env::set_current_dir(&current).expect("enter repository");
    let _restore = Restore(previous);
    let _guard = enter_shared_graph_session();
    seed_graph_imports();
    let graph = build_import_graph_at(&[String::from(".")], &current, None);
    assert!(
        graph.edges.contains(&ImportEdge::new("orders.py", "invoices.py", 9))
            && graph.edges.contains(&ImportEdge::new("invoices.py", "orders.py", 3))
    );
    assert_mod_edge(&graph, "src/lib.rs", "src/rust_util.rs", 7);
    assert!(!graph.sources["orders.py"].is_loaded() && !graph.sources["src/lib.rs"].is_loaded());
}

fn extracted(source: &str) -> Vec<RustImport> {
    let tree = parse_tree(Language::Rust, source.as_bytes()).expect("valid Rust");
    extract_rust_imports(source, &tree)
}

fn inputs(files: &[(&str, &str)]) -> (Vec<SourceFile>, FxHashMap<String, Vec<RustImport>>) {
    let sources = files.iter().map(|(path, text)| SourceFile::new(*path, *text)).collect();
    let imports = files
        .iter()
        .map(|(path, text)| (path.to_string(), extracted(text)))
        .collect();
    (sources, imports)
}

fn graph(files: &[(&str, &str)]) -> Vec<ImportEdge> {
    let (sources, imports) = inputs(files);
    read_rust_edges(&sources, &imports)
}

fn expected(edges: &[(&str, &str, usize)]) -> Vec<ImportEdge> {
    edges
        .iter()
        .map(|(source, target, line)| ImportEdge::new(*source, *target, *line))
        .collect()
}

#[test]
fn extracts_use_trees_and_test_scopes() {
    assert_eq!(
        extracted("mod alpha;\nmod beta {\n    use crate::alpha::Thing;\n}\n"),
        vec![
            rust_import(1, "alpha", true, false),
            rust_import(3, "crate::alpha::Thing", false, false)
        ]
    );
    let imports = extracted(
        "#[cfg(test)]\nmod tests {\n use super::*;\n}\n#[test]\nfn f() {\n use crate::fixture;\n}\nuse serde::Serialize;\n",
    );
    assert!(imports[0].in_test && imports[1].in_test && !imports[2].in_test);
    assert_eq!(external_crates_in_imports(&imports), vec![(9, String::from("serde"))]);
}

#[test]
fn separates_mod_edges_and_resolves_use_edges() {
    let files = [
        (
            "src/lib.rs",
            "mod alpha;\n#[path = \"nested/custom.rs\"] mod custom;\ninclude!(\"generated.rs\");\npub struct Thing;\n",
        ),
        (
            "src/alpha.rs",
            "use super::Thing;\nfn load() {\n include!(\"generated.rs\");\n}\n",
        ),
        ("src/nested/custom.rs", ""),
        ("src/generated.rs", ""),
    ];
    let (sources, imports) = inputs(&files);
    let (use_edges, mod_edges) = read_rust_split_edges(&sources, &imports);
    assert_eq!(use_edges, expected(&[("src/alpha.rs", "src/lib.rs", 1)]));
    assert_eq!(
        mod_edges,
        expected(&[
            ("src/alpha.rs", "src/generated.rs", 3),
            ("src/lib.rs", "src/alpha.rs", 1),
            ("src/lib.rs", "src/generated.rs", 3),
            ("src/lib.rs", "src/nested/custom.rs", 2),
        ])
    );
}

#[test]
fn resolves_use_edges() {
    let edges = graph(&[
        ("src/lib.rs", "mod alpha;\nmod helpers;\npub use crate::alpha::Thing;\n"),
        (
            "src/alpha.rs",
            "use super::helpers::help;\nuse crate::beta::{self, Beta};\n",
        ),
        ("src/helpers.rs", "pub fn help() {}\n"),
        ("src/beta/mod.rs", "use crate::alpha::Thing;\n"),
    ]);
    assert!(edges.contains(&ImportEdge::new("src/alpha.rs", "src/beta/mod.rs", 2)));
    assert!(edges.contains(&ImportEdge::new("src/alpha.rs", "src/helpers.rs", 1)));
    assert!(edges.contains(&ImportEdge::new("src/lib.rs", "src/alpha.rs", 3)));
}
