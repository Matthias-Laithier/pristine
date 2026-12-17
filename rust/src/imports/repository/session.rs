//! Per-scan graph session caches.

use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

use rustc_hash::FxHashMap;
use tree_sitter::Tree;

use crate::imports::edges::{ImportEdge, SourceFile};
use crate::imports::python_statements::{PythonImport, enter_import_cache, exit_import_cache, parse_python_ast};
use crate::imports::repository::roots::RootCaches;
use crate::imports::script_imports::tsconfig::{enter_tsconfig_cache, exit_tsconfig_cache};

pub type StatMap = FxHashMap<String, Option<std::fs::Metadata>>;

#[derive(Debug, Clone, Default)]
pub struct ListedFiles {
    pub files: Vec<String>,
    pub stats: StatMap,
}

#[derive(Debug, Clone, Default)]
pub struct ExpandedFiles {
    pub files: Vec<String>,
    pub stats: StatMap,
}

#[derive(Debug, Clone, Default)]
pub struct ImportGraph {
    pub sources: FxHashMap<String, SourceFile>,
    pub edges: Vec<ImportEdge>,
}

pub const MAX_CACHED_ASTS: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct FileKey {
    root: PathBuf,
    current: String,
    suffixes: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct ExpandedKey {
    current: String,
    paths: Vec<String>,
    suffixes: Option<Vec<String>>,
}

#[derive(Default)]
pub struct GraphSession {
    active: bool,
    roots: RootCaches,
    graphs: FxHashMap<(String, Vec<String>), ImportGraph>,
    files: FxHashMap<FileKey, ListedFiles>,
    expanded: FxHashMap<ExpandedKey, ExpandedFiles>,
    file_stats: StatMap,
    asts: FxHashMap<(String, usize, u64), Option<Tree>>,
    ast_order: Vec<(String, usize, u64)>,
    sources: FxHashMap<String, Option<SourceFile>>,
    py_imports: FxHashMap<String, Vec<PythonImport>>,
    script_specs: FxHashMap<String, Vec<(String, usize)>>,
}

fn text_hash(text: &str) -> u64 {
    let mut hasher = rustc_hash::FxHasher::default();
    text.hash(&mut hasher);
    hasher.finish()
}

fn suffix_key(suffixes: Option<&[&str]>) -> Option<Vec<String>> {
    suffixes.map(|suffixes| suffixes.iter().map(|suffix| suffix.to_string()).collect())
}

impl GraphSession {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn enter(&mut self) {
        self.active = true;
        enter_import_cache();
        enter_tsconfig_cache(None);
    }

    fn clear_all(&mut self) {
        self.roots.clear();
        self.graphs.clear();
        self.files.clear();
        self.expanded.clear();
        self.file_stats.clear();
        self.asts.clear();
        self.ast_order.clear();
        self.sources.clear();
        self.py_imports.clear();
        self.script_specs.clear();
    }

    pub fn exit(&mut self) {
        self.active = false;
        exit_import_cache();
        exit_tsconfig_cache();
        self.clear_all();
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    pub fn cached_files(
        &mut self,
        root: &Path,
        current: &str,
        suffixes: Option<&[&str]>,
        compute: impl FnOnce() -> ListedFiles,
    ) -> ListedFiles {
        if !self.active {
            let listed = compute();
            return listed;
        }
        let key = FileKey {
            root: root.to_path_buf(),
            current: current.to_string(),
            suffixes: suffix_key(suffixes),
        };
        if let Some(cached) = self.files.get(&key) {
            return cached.clone();
        }
        let listed = compute();
        self.file_stats.extend(listed.stats.clone());
        self.files.insert(key, listed.clone());
        listed
    }

    pub fn listed_files(&self, root: &Path, current: &str) -> Option<&ListedFiles> {
        if !self.active {
            return None;
        }
        self.files.get(&FileKey {
            root: root.to_path_buf(),
            current: current.to_string(),
            suffixes: None,
        })
    }

    pub fn cached_expanded(
        &mut self,
        current: &str,
        paths: &[String],
        suffixes: Option<&[&str]>,
        compute: impl FnOnce(&mut Self) -> ExpandedFiles,
    ) -> ExpandedFiles {
        if !self.active {
            return compute(self);
        }
        let key = ExpandedKey {
            current: current.to_string(),
            paths: paths.to_vec(),
            suffixes: suffix_key(suffixes),
        };
        if let Some(cached) = self.expanded.get(&key) {
            return cached.clone();
        }
        let expanded = compute(self);
        self.expanded.insert(key, expanded.clone());
        expanded
    }

    pub fn file_stats(&self) -> &StatMap {
        &self.file_stats
    }

    pub fn root_caches(&mut self) -> Option<&mut RootCaches> {
        self.active.then_some(&mut self.roots)
    }

    fn store_ast(&mut self, key: (String, usize, u64), tree: Option<Tree>) {
        if self.asts.contains_key(&key) {
            self.ast_order.retain(|existing| existing != &key);
        } else if self.ast_order.len() >= MAX_CACHED_ASTS && !self.ast_order.is_empty() {
            let oldest = self.ast_order.remove(0);
            self.asts.remove(&oldest);
        }
        self.ast_order.push(key.clone());
        self.asts.insert(key, tree);
    }

    pub fn parsed_ast(&mut self, path: &str, text: &str) -> Option<Tree> {
        let key = (path.to_string(), text.len(), text_hash(text));
        if !self.active {
            return parse_python_ast(text);
        }
        if let Some(cached) = self.asts.get(&key) {
            let value = cached.clone();
            if let Some(position) = self.ast_order.iter().position(|existing| existing == &key) {
                let entry = self.ast_order.remove(position);
                self.ast_order.push(entry);
            }
            return value;
        }
        let tree = parse_python_ast(text);
        self.store_ast(key, tree.clone());
        tree
    }

    pub fn existing_ast(&self, path: &str, text: &str) -> Option<Tree> {
        if !self.active {
            return None;
        }
        self.asts
            .get(&(path.to_string(), text.len(), text_hash(text)))
            .cloned()
            .flatten()
    }

    pub fn read_source(&mut self, path: &str) -> Option<SourceFile> {
        if !self.active {
            return read_source_file(path);
        }
        if let Some(cached) = self.sources.get(path) {
            return cached.clone();
        }
        let source = read_source_file(path);
        self.sources.insert(path.to_string(), source.clone());
        source
    }

    pub fn existing_sources(&self) -> FxHashMap<String, Option<SourceFile>> {
        if self.active {
            self.sources.clone()
        } else {
            FxHashMap::default()
        }
    }

    pub fn remember_imports(
        &mut self,
        python: FxHashMap<String, Vec<PythonImport>>,
        scripts: FxHashMap<String, Vec<(String, usize)>>,
    ) {
        if self.active {
            self.py_imports.extend(python);
            self.script_specs.extend(scripts);
        }
    }

    pub fn remember_sources(&mut self, sources: FxHashMap<String, Option<SourceFile>>) {
        if self.active {
            self.sources.extend(sources);
        }
    }

    pub fn cached_python_imports(&self, path: &str) -> Option<&Vec<PythonImport>> {
        if !self.active {
            return None;
        }
        self.py_imports.get(path)
    }

    pub fn cached_script_specifiers(&self, path: &str) -> Option<&Vec<(String, usize)>> {
        if !self.active {
            return None;
        }
        self.script_specs.get(path)
    }

    pub fn cached_graph(&mut self, paths: &[String], compute: impl FnOnce(&mut Self) -> ImportGraph) -> ImportGraph {
        if !self.active {
            return compute(self);
        }
        let key = (crate::imports::edges::cwd_realpath(), paths.to_vec());
        if let Some(cached) = self.graphs.get(&key) {
            return cached.clone();
        }
        let graph = compute(self);
        self.graphs.insert(key, graph.clone());
        graph
    }
}

pub fn read_source_file(path: &str) -> Option<SourceFile> {
    let text = crate::imports::edges::read_source_text(path)?;
    if is_generated(&text) {
        return None;
    }
    Some(SourceFile::new(path, text))
}

/// Generated-file detection shared with the repository source reader. Kept
/// local until the files classification module is linked into this crate.
pub fn is_generated(text: &str) -> bool {
    const GENERATED_MARKER_LINES: usize = 15;
    const PROSE_MARKER_LINES: usize = 5;
    const GENERATOR_MARKERS: &[&str] = &["@generated", "code generated", "do not edit the class manually"];
    const PROSE_PRONE_MARKERS: &[&str] = &["do not edit", "auto-generated", "autogenerated"];
    const GENERATOR_FIRST_LINE_MARKERS: &[&str] = &["generated by", "generated with"];
    let header: Vec<String> = text
        .split('\n')
        .take(GENERATED_MARKER_LINES)
        .map(|line| line.trim_end_matches('\r').to_ascii_lowercase())
        .collect();
    let first_line = header.first().map(String::as_str).unwrap_or("");
    let marked = header
        .iter()
        .any(|line| GENERATOR_MARKERS.iter().any(|marker| contains_marker(line, marker)))
        || header
            .iter()
            .take(PROSE_MARKER_LINES)
            .any(|line| PROSE_PRONE_MARKERS.iter().any(|marker| contains_marker(line, marker)));
    marked
        || GENERATOR_FIRST_LINE_MARKERS
            .iter()
            .any(|marker| first_line.contains(marker))
}

fn contains_marker(line: &str, marker: &str) -> bool {
    let mut start = 0usize;
    while let Some(position) = line[start..].find(marker) {
        let absolute = start + position;
        let previous = line[..absolute].chars().next_back();
        if previous.is_some_and(|previous| matches!(previous, '"' | '\'' | '`')) {
            start = absolute + marker.len();
            continue;
        }
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_generated_headers() {
        assert!(is_generated("// @generated\nvalue\n"));
        assert!(is_generated("# autogenerated file\n"));
        assert!(is_generated("Generated by tool\n"));
        assert!(!is_generated("normal source\n"));
        assert!(!is_generated("\"@generated\" in a string\n"));
    }

    #[test]
    fn session_caches_sources_and_imports() {
        let mut session = GraphSession::new();
        session.enter();
        let python = FxHashMap::from_iter([("a.py".to_string(), vec![PythonImport::bare(1, 0, "b")])]);
        session.remember_imports(python, FxHashMap::default());
        assert_eq!(
            session.cached_python_imports("a.py").map(Vec::as_slice),
            Some(&[PythonImport::bare(1, 0, "b")][..])
        );
        session.exit();
        assert!(session.cached_python_imports("a.py").is_none());
    }

    #[test]
    fn parsed_asts_are_cached_and_evicted() {
        let mut session = GraphSession::new();
        session.enter();
        let tree = session.parsed_ast("a.py", "import os\n");
        assert!(tree.is_some());
        assert!(session.existing_ast("a.py", "import os\n").is_some());
        assert!(session.existing_ast("a.py", "import sys\n").is_none());
        for index in 0..(MAX_CACHED_ASTS + 2) {
            let _ = session.parsed_ast(&format!("file{index}.py"), "import os\n");
        }
        assert!(session.ast_order.len() <= MAX_CACHED_ASTS);
        session.exit();
    }
}
