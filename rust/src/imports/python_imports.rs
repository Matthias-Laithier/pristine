//! Python import graph construction.
//!
//! Candidate specifiers are found with a tolerant regex first; only files that
//! participate in a candidate cycle are re-read with full tree-sitter import
//! extraction, which keeps large repositories fast while preserving precision.

use std::sync::LazyLock;

use regex::Regex;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::imports::cycles::{cyclic_components, dependency_graph};
use crate::imports::edges::{ImportEdge, SourceFile};
use crate::imports::paths::dirname;
use crate::imports::python_modules::{ModuleIndex, PACKAGE_INIT, PythonModule, dotted_prefixes, python_module};
use crate::imports::python_statements::{PythonImport, WILDCARD, fold_identifiers, may_have_imports, python_imports};

pub const CONTINUED_LINE: &str = r"[^\n;]*(?:\\\n[^\n;]*)*";

static IMPORT_CANDIDATES: LazyLock<Regex> = LazyLock::new(|| {
    let pattern = format!(
        "(?:from\\s+(?P<module>\\.*[\\w.]*)\\s+import\\s+(?P<names>\\([^)]*\\)|{continued})|\
         import\\s+(?P<modules>{continued})|\
         (?:import_module|__import__)\\s*\\(\\s*['\"](?P<dynamic>[\\w.]+)['\"])",
        continued = CONTINUED_LINE
    );
    Regex::new(&pattern).expect("candidate import regex is valid")
});

static LINE_COMMENT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"#[^\n]*").expect("line comment regex is valid"));

const SEPARATORS: &[char] = &['(', ')', ',', '\\'];

/// Parse a comma separated import listing, ignoring comments and wildcards.
pub fn listed_names(listing: &str) -> Vec<String> {
    let cleaned = if listing.contains('#') {
        LINE_COMMENT.replace_all(listing, "")
    } else {
        std::borrow::Cow::Borrowed(listing)
    };
    let translated: String = cleaned
        .chars()
        .map(|ch| if SEPARATORS.contains(&ch) { ',' } else { ch })
        .collect();
    translated
        .split(',')
        .filter_map(|entry| {
            let word = entry.split_whitespace().next()?;
            (word != WILDCARD).then(|| word.to_string())
        })
        .collect()
}

/// Tolerant candidate import extraction used before a full parse.
pub fn candidate_imports(text: &str) -> Vec<PythonImport> {
    if !may_have_imports(text) {
        return Vec::new();
    }
    let folded = fold_identifiers(text);
    let mut found = Vec::new();
    for captures in IMPORT_CANDIDATES.captures_iter(folded.as_ref()) {
        if let Some(module) = captures.name("module") {
            let raw = module.as_str();
            let dotted = raw.trim_start_matches('.');
            let level = raw.len() - dotted.len();
            let names = captures
                .name("names")
                .map(|names| listed_names(names.as_str()))
                .unwrap_or_default();
            found.push(PythonImport {
                line: 0,
                level,
                module: dotted.to_string(),
                names,
            });
            continue;
        }
        if let Some(modules) = captures.name("modules") {
            for name in listed_names(modules.as_str()) {
                found.push(PythonImport::bare(0, 0, name));
            }
            continue;
        }
        if let Some(dynamic) = captures.name("dynamic") {
            found.push(PythonImport::bare(0, 0, dynamic.as_str()));
        }
    }
    found
}

fn append_module_edges(
    module: &PythonModule,
    statements: &[PythonImport],
    index: &ModuleIndex,
    edges: &mut Vec<ImportEdge>,
) {
    let source = module.path.as_str();
    for statement in statements {
        let module_name = statement.module.as_str();
        let is_simple = statement.level == 0
            && (statement.names.is_empty() || (!module_name.is_empty() && !index.parent_modules.contains(module_name)));
        if is_simple && index.by_name.contains_key(module_name) {
            if let Some(target) = index.absolute(module, module_name) {
                edges.push(ImportEdge::new(source, target, statement.line));
            }
        }
        if is_simple {
            continue;
        }
        for target in index.targets(module, statement) {
            edges.push(ImportEdge::new(source, target, statement.line));
        }
    }
}

/// Build edges for the given modules, preserving module order.
pub fn module_edges(
    index: &ModuleIndex,
    modules: &[PythonModule],
    imports: &FxHashMap<String, Vec<PythonImport>>,
) -> Vec<ImportEdge> {
    let mut edges = Vec::new();
    for module in modules {
        if let Some(statements) = imports.get(&module.path) {
            append_module_edges(module, statements, index, &mut edges);
        }
    }
    edges
}

pub fn python_modules(paths: &[String], candidates: &[PythonImport]) -> Vec<PythonModule> {
    let package_directories: FxHashSet<String> = paths
        .iter()
        .filter(|path| *path == PACKAGE_INIT || path.ends_with("/__init__.py"))
        .map(|path| dirname(path).to_string())
        .collect();
    let imported_prefixes = dotted_prefixes(candidates);
    paths
        .iter()
        .filter_map(|path| python_module(path, &package_directories, &imported_prefixes))
        .collect()
}

/// Candidate-cycle detection: only files inside a candidate cycle are parsed
/// exactly.
pub fn read_python_edges(files: &[SourceFile]) -> Vec<ImportEdge> {
    let texts: Vec<(&str, &str)> = files.iter().map(|file| (file.path.as_str(), file.text())).collect();
    let candidates: FxHashMap<String, Vec<PythonImport>> = texts
        .iter()
        .map(|(path, text)| (path.to_string(), candidate_imports(text)))
        .collect();
    let paths: Vec<String> = texts.iter().map(|(path, _)| path.to_string()).collect();
    let all_candidates: Vec<PythonImport> = candidates.values().flatten().cloned().collect();
    let modules = python_modules(&paths, &all_candidates);
    let index = ModuleIndex::new(modules.clone());
    let possible_edges = module_edges(&index, &modules, &candidates);
    let suspects: FxHashSet<String> = cyclic_components(&dependency_graph(&possible_edges))
        .into_iter()
        .flatten()
        .collect();
    if suspects.is_empty() {
        return Vec::new();
    }
    let texts_by_path: FxHashMap<&str, &str> = texts.into_iter().collect();
    let exact: FxHashMap<String, Vec<PythonImport>> = modules
        .iter()
        .filter(|module| suspects.contains(&module.path))
        .filter_map(|module| {
            texts_by_path
                .get(module.path.as_str())
                .map(|text| (module.path.clone(), python_imports(text)))
        })
        .collect();
    module_edges(&index, &modules, &exact)
}

fn file_imports(text: &str) -> Vec<PythonImport> {
    if !may_have_imports(text) {
        Vec::new()
    } else {
        python_imports(text)
    }
}

/// Full extraction, optionally seeded with imports already parsed by the check
/// workers.
pub fn read_all_python_edges(
    files: &[SourceFile],
    pre_parsed: Option<&FxHashMap<String, Vec<PythonImport>>>,
) -> Vec<ImportEdge> {
    let mut parsed: FxHashMap<String, Vec<PythonImport>> = FxHashMap::default();
    let mut paths = Vec::with_capacity(files.len());
    let mut all_statements = Vec::new();
    for file in files {
        let statements = pre_parsed
            .and_then(|parsed| parsed.get(&file.path))
            .cloned()
            .unwrap_or_else(|| file_imports(file.text()));
        all_statements.extend(statements.iter().cloned());
        paths.push(file.path.clone());
        parsed.insert(file.path.clone(), statements);
    }
    let modules = python_modules(&paths, &all_statements);
    let index = ModuleIndex::new(modules.clone());
    let mut edges = Vec::new();
    for module in &modules {
        if let Some(statements) = parsed.get(&module.path) {
            append_module_edges(module, statements, &index, &mut edges);
        }
    }
    edges
}

/// Absolute imports with a module name, for external dependency reporting.
pub fn python_external_imports(text: &str) -> Vec<(String, usize)> {
    python_imports(text)
        .into_iter()
        .filter(|statement| statement.level == 0 && !statement.module.is_empty())
        .map(|statement| (statement.module, statement.line))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listed_names_strips_comments_parentheses_and_wildcards() {
        assert_eq!(
            listed_names("(\n    one,  # keep\n    two as alias,\n    *,\n)"),
            vec!["one", "two"]
        );
        assert!(listed_names("*, # all").is_empty());
        assert_eq!(listed_names("a \\\n b"), vec!["a", "b"]);
    }

    #[test]
    fn candidate_imports_handles_plain_from_relative_and_dynamic() {
        let source =
            "import os, sys\nfrom .pkg import (a, b)\nx = import_module('dyn.mod')\ny = __import__(\"other\")\n";
        let found = candidate_imports(source);
        assert!(found.contains(&PythonImport::new(0, 0, "os", Vec::<String>::new())));
        assert!(found.contains(&PythonImport::new(0, 0, "sys", Vec::<String>::new())));
        assert!(found.contains(&PythonImport::new(0, 1, "pkg", ["a", "b"])));
        assert!(found.contains(&PythonImport::new(0, 0, "dyn.mod", Vec::<String>::new())));
        assert!(found.contains(&PythonImport::new(0, 0, "other", Vec::<String>::new())));
    }

    #[test]
    fn candidate_imports_require_import_keyword() {
        assert!(candidate_imports("x = 1\n").is_empty());
        assert!(!candidate_imports("import os\n").is_empty());
    }

    #[test]
    fn candidate_imports_fold_compatibility_identifiers() {
        assert_eq!(
            candidate_imports("\u{ff49}mportlib.\u{ff49}mport_module('taxes')\n"),
            vec![PythonImport::bare(0, 0, "taxes")]
        );
        assert_eq!(
            candidate_imports("\u{ff49}mport \u{ff4f}\u{ff53}\n"),
            vec![PythonImport::bare(0, 0, "os")]
        );
    }

    #[test]
    fn module_edges_emit_simple_and_member_targets() {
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

    #[test]
    fn candidate_edges_only_parse_files_in_cycles() {
        let files = vec![
            SourceFile::new("a.py", "import b\n"),
            SourceFile::new("b.py", "import a\n"),
            SourceFile::new("c.py", "import a\n"),
        ];
        let edges = read_python_edges(&files);
        assert!(edges.iter().all(|edge| edge.source != "c.py"));
        assert!(edges.iter().any(|edge| edge.source == "a.py" && edge.target == "b.py"));
        assert!(edges.iter().any(|edge| edge.source == "b.py" && edge.target == "a.py"));
    }

    #[test]
    fn acyclic_candidate_graph_has_no_edges() {
        let files = vec![
            SourceFile::new("a.py", "import b\n"),
            SourceFile::new("b.py", "value = 1\n"),
        ];
        assert!(read_python_edges(&files).is_empty());
    }

    #[test]
    fn pre_parsed_imports_skip_file_reads() {
        let files = vec![SourceFile::new("a.py", "import b\n"), SourceFile::new("b.py", "")];
        let mut pre_parsed = FxHashMap::default();
        pre_parsed.insert(
            "a.py".to_string(),
            vec![PythonImport::new(7, 0, "b", Vec::<String>::new())],
        );
        pre_parsed.insert("b.py".to_string(), Vec::new());
        let edges = read_all_python_edges(&files, Some(&pre_parsed));
        assert_eq!(edges, vec![ImportEdge::new("a.py", "b.py", 7)]);
    }

    #[test]
    fn external_imports_exclude_relative_and_empty_modules() {
        let source = "import os\nfrom . import local\nfrom pkg.sub import thing\n";
        let found = python_external_imports(source);
        assert!(found.contains(&("os".to_string(), 1)));
        assert!(found.contains(&("pkg.sub".to_string(), 3)));
        assert!(!found.iter().any(|(module, _)| module.is_empty()));
    }

    #[test]
    fn python_modules_skips_plain_files_without_package_chain() {
        let paths = vec![String::from("script.py"), String::from("pkg/__init__.py")];
        let modules = python_modules(&paths, &[]);
        assert!(modules.iter().any(|module| module.path == "pkg/__init__.py"));
    }
}
