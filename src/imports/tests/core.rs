use rustc_hash::FxHashSet;

use crate::imports::barrels::is_pure_barrel;
use crate::imports::cycles::{DependencyGraph, cyclic_components, dependency_graph, import_cycles};
use crate::imports::edges::{ImportEdge, SourceFile};
use crate::imports::paths::{normpath, path_suffix, splitext};
use crate::imports::python_imports::read_all_python_edges;
use crate::imports::python_modules::{ModuleIndex, PythonModule};
use crate::imports::python_statements::{PythonImport, may_import_dynamically, python_imports};

#[test]
fn path_tables() {
    for (input, expected) in [("", "."), ("./a//b/../c/", "a/c"), ("///a", "/a")] {
        assert_eq!(normpath(input), expected);
    }
    for (input, expected) in [("a.tar.gz", ("a.tar", ".gz")), (".bashrc", (".bashrc", ""))] {
        assert_eq!(splitext(input), expected);
    }
    for (input, expected) in [("a/b.ts", ".ts"), ("a.b/c", "")] {
        assert_eq!(path_suffix(input), expected);
    }
}

#[test]
fn barrel_tables() {
    for (path, text, expected) in [
        ("src/pkg/index.ts", "export const value = 1;", true),
        ("src/pkg/app.ts", "export const value = 1;", false),
        ("pkg/__init__.py", "", true),
        (
            "pkg/__init__.py",
            "\"\"\"Docs.\"\"\"\nimport os\n__all__ = [\"os\"]\n",
            true,
        ),
        (
            "pkg/__init__.py",
            "from __future__ import annotations\nfrom .thing import value\n",
            true,
        ),
        ("pkg/__init__.py", "import os\n\ndef helper():\n    return 1\n", false),
        ("pkg/__init__.py", "value = 1\n", false),
        ("pkg/__init__.py", "f\"doc {value}\"\n", false),
        ("pkg/__init__.py", "__all__ = other = [\"thing\"]\n", false),
    ] {
        assert_eq!(is_pure_barrel(path, text), expected, "{path}");
    }
    let lazy_rust = SourceFile::lazy("src/lib.rs");
    assert!(!crate::imports::barrels::is_pure_barrel_source(&lazy_rust));
    assert!(!lazy_rust.is_loaded());
    let lazy_index = SourceFile::lazy("src/index.ts");
    assert!(crate::imports::barrels::is_pure_barrel_source(&lazy_index));
    assert!(!lazy_index.is_loaded());
}

fn dependency(edges: &[(&str, &str)]) -> DependencyGraph {
    let edges: Vec<ImportEdge> = edges
        .iter()
        .map(|(source, target)| ImportEdge::new(*source, *target, 1))
        .collect();
    dependency_graph(&edges)
}

#[test]
fn cycles_and_deep_chains() {
    let graph = dependency(&[("b", "c"), ("a", "c"), ("a", "b"), ("a", "a")]);
    assert_eq!(graph["a"], vec!["b", "c"]);
    let graph = dependency(&[("a", "b"), ("b", "a"), ("c", "a"), ("d", "d")]);
    let components = cyclic_components(&graph);
    assert_eq!(components.len(), 1);
    assert!(components[0].contains("a") && components[0].contains("b"));
    let graph = dependency(&[("a", "b"), ("b", "c"), ("c", "a"), ("a", "c")]);
    let checked: FxHashSet<String> = ["b".to_string()].into_iter().collect();
    let cycles = import_cycles(&graph, &checked);
    assert_eq!(cycles.len(), 1);
    assert_eq!(cycles[0].component_size, 3);
    assert_eq!(cycles[0].path.first().map(String::as_str), Some("b"));
    assert_eq!(cycles[0].path.last().map(String::as_str), Some("b"));
    let mut edges: Vec<ImportEdge> = (0..20_000)
        .map(|index| ImportEdge::new(format!("n{index}"), format!("n{}", index + 1), 1))
        .collect();
    edges.push(ImportEdge::new("n20000", "n0", 1));
    let components = cyclic_components(&dependency_graph(&edges));
    assert_eq!(components.len(), 1);
    assert_eq!(components[0].len(), 20_001);
}

fn imp(line: usize, level: usize, module: &str) -> PythonImport {
    PythonImport::bare(line, level, module)
}

fn named(line: usize, level: usize, module: &str, names: &[&str]) -> PythonImport {
    PythonImport::new(line, level, module, names.iter().copied())
}

fn module(path: &str, name: &str, root: &str) -> PythonModule {
    PythonModule::new(path, name, root)
}

#[test]
fn statements_dynamic_lazy_and_compatibility() {
    assert_eq!(
        python_imports("import os, sys as system\nfrom pkg.mod import first, second as alias\n"),
        vec![
            named(2, 0, "pkg.mod", &["first", "second"]),
            imp(1, 0, "os"),
            imp(1, 0, "sys")
        ]
    );
    let found = python_imports("import importlib\nx = importlib.import_module('a.b')\ny = __import__(\"c\")\n");
    let modules: Vec<&str> = found.iter().map(|statement| statement.module.as_str()).collect();
    assert!(modules.contains(&"a.b") && modules.contains(&"c") && modules.contains(&"importlib"));
    let source = "import importlib\n\n\ndef load():\n    \u{ff49}mportlib.\u{ff49}mport_module('taxes')\n";
    assert!(may_import_dynamically(source) && python_imports(source).contains(&imp(5, 0, "taxes")));
}

#[test]
fn module_naming_and_index_resolution() {
    let importer = module("app/main.py", "app.main", "app");
    let index = ModuleIndex::new(vec![
        importer.clone(),
        module("app/util.py", "app.util", "app"),
        module("vendor/util.py", "app.util", "vendor"),
    ]);
    assert_eq!(index.absolute(&importer, "app.util").as_deref(), Some("app/util.py"));
    let importer = module("pkg/sub/main.py", "main", "pkg/sub");
    let index = ModuleIndex::new(vec![
        importer.clone(),
        module("pkg/sub/helper.py", "helper", "pkg/sub"),
        module("pkg/__init__.py", "pkg", "pkg"),
    ]);
    assert_eq!(
        index.targets(&importer, &imp(1, 1, "helper")),
        vec!["pkg/sub/helper.py"]
    );
    assert_eq!(index.targets(&importer, &imp(1, 2, "")), vec!["pkg/__init__.py"]);
}

#[test]
fn exact_python_edges() {
    let files = vec![
        SourceFile::new("app/main.py", "import pkg.helper\nfrom pkg import helper\n"),
        SourceFile::new("pkg/__init__.py", ""),
        SourceFile::new("pkg/helper.py", ""),
    ];
    let edges = read_all_python_edges(&files, None);
    let targets: Vec<&str> = edges
        .iter()
        .filter(|edge| edge.source == "app/main.py")
        .map(|edge| edge.target.as_str())
        .collect();
    assert_eq!(targets, vec!["pkg/helper.py", "pkg/helper.py"]);
}
