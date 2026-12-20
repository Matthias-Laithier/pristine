use std::borrow::Cow;
use std::sync::LazyLock;

use regex::{Captures, Regex};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::imports::cycles::{cyclic_components, dependency_graph};
use crate::imports::edges::{ImportEdge, SourceFile};
use crate::imports::paths::dirname;
use crate::imports::python_modules::{ModuleIndex, PACKAGE_INIT, PythonModule, dotted_prefixes, python_module};
use crate::imports::python_statements::{PythonImport, WILDCARD, fold_identifiers, may_have_imports, python_imports};

pub const CONTINUED_LINE: &str = r"[^\n;]*(?:\\\n[^\n;]*)*";

const SEPARATORS: &[char] = &['(', ')', ',', '\\'];

static IMPORT_CANDIDATES: LazyLock<Option<Regex>> = LazyLock::new(|| {
    let pattern = format!(
        "(?:from\\s+(?P<module>\\.*[\\w.]*)\\s+import\\s+(?P<names>\\([^)]*\\)|{continued})|\
         import\\s+(?P<modules>{continued})|\
         (?:import_module|__import__)\\s*\\(\\s*['\"](?P<dynamic>[\\w.]+)['\"])",
        continued = CONTINUED_LINE
    );
    Regex::new(&pattern).ok()
});

static LINE_COMMENT: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"#[^\n]*").ok());

fn clean_listing(listing: &str) -> Cow<'_, str> {
    if !listing.contains('#') {
        return Cow::Borrowed(listing);
    }
    LINE_COMMENT
        .as_ref()
        .map_or(Cow::Borrowed(listing), |regex| regex.replace_all(listing, ""))
}

pub fn listed_names(listing: &str) -> Vec<String> {
    let cleaned = clean_listing(listing);
    let translated: String = cleaned
        .chars()
        .map(|ch| if SEPARATORS.contains(&ch) { ',' } else { ch })
        .collect();
    translated
        .split(',')
        .filter_map(|entry| entry.split_whitespace().next())
        .filter(|word| *word != WILDCARD)
        .map(str::to_string)
        .collect()
}

fn push_candidate(found: &mut Vec<PythonImport>, captures: &Captures<'_>) {
    if let Some(module) = captures.name("module") {
        let raw = module.as_str();
        let dotted = raw.trim_start_matches('.');
        let names = captures
            .name("names")
            .map(|names| listed_names(names.as_str()))
            .unwrap_or_default();
        found.push(PythonImport {
            line: 0,
            level: raw.len() - dotted.len(),
            module: dotted.to_string(),
            names,
        });
    } else if let Some(modules) = captures.name("modules") {
        found.extend(
            listed_names(modules.as_str())
                .into_iter()
                .map(|name| PythonImport::bare(0, 0, name)),
        );
    } else if let Some(dynamic) = captures.name("dynamic") {
        found.push(PythonImport::bare(0, 0, dynamic.as_str()));
    }
}

pub fn candidate_imports(text: &str) -> Vec<PythonImport> {
    if !may_have_imports(text) {
        return Vec::new();
    }
    let Some(regex) = IMPORT_CANDIDATES.as_ref() else {
        return Vec::new();
    };
    let folded = fold_identifiers(text);
    let mut found = Vec::new();
    for captures in regex.captures_iter(folded.as_ref()) {
        push_candidate(&mut found, &captures);
    }
    found
}

pub(crate) fn append_module_edges(
    module: &PythonModule,
    statements: &[PythonImport],
    index: &ModuleIndex,
    edges: &mut Vec<ImportEdge>,
) {
    for statement in statements {
        let simple = statement.level == 0
            && (statement.names.is_empty()
                || (!statement.module.is_empty() && !index.parent_modules.contains(&statement.module)));
        let target = simple.then(|| index.absolute(module, &statement.module)).flatten();
        if let Some(target) = target {
            edges.push(ImportEdge::new(&module.path, target, statement.line));
        }
        if simple {
            continue;
        }
        for target in index.targets(module, statement) {
            edges.push(ImportEdge::new(&module.path, target, statement.line));
        }
    }
}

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
            .unwrap_or_else(|| python_imports(file.text()));
        all_statements.extend(statements.iter().cloned());
        paths.push(file.path.clone());
        parsed.insert(file.path.clone(), statements);
    }
    let modules = python_modules(&paths, &all_statements);
    let index = ModuleIndex::new(modules.clone());
    module_edges(&index, &modules, &parsed)
}

pub fn python_external_imports(text: &str) -> Vec<(String, usize)> {
    python_imports(text)
        .into_iter()
        .filter(|statement| statement.level == 0 && !statement.module.is_empty())
        .map(|statement| (statement.module, statement.line))
        .collect()
}
