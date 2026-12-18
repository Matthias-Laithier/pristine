use std::path::{Path, PathBuf};

use rustc_hash::FxHashMap;
use tree_sitter::Tree;

use crate::imports::edges::{ImportEdge, SourceFile};
use crate::imports::python_statements::{PythonImport, enter_import_cache, exit_import_cache};
use crate::imports::repository::roots::RootCaches;
use crate::imports::rust_imports::RustImport;
use crate::imports::script_imports::tsconfig::{enter_tsconfig_cache, exit_tsconfig_cache};

pub const MAX_CACHED_ASTS: usize = 64;

pub type StatMap = FxHashMap<String, Option<std::fs::Metadata>>;

#[derive(Debug, Clone, Default)]
pub struct ListedFiles {
    pub files: Vec<String>,
    pub stats: StatMap,
}

pub type ExpandedFiles = ListedFiles;

#[derive(Debug, Clone, Default)]
pub struct ImportGraph {
    pub sources: FxHashMap<String, SourceFile>,
    pub edges: Vec<ImportEdge>,
    pub rust_mod_edges: Vec<ImportEdge>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct FileKey {
    root: PathBuf,
    current: String,
    suffixes: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct ExpandedKey {
    current: String,
    paths: Vec<String>,
    suffixes: Option<Vec<String>>,
}

#[derive(Default)]
pub struct GraphSession {
    pub(super) active: bool,
    pub(super) roots: RootCaches,
    pub(super) graphs: FxHashMap<(String, Vec<String>), ImportGraph>,
    pub(super) files: FxHashMap<FileKey, ListedFiles>,
    pub(super) expanded: FxHashMap<ExpandedKey, ExpandedFiles>,
    pub(super) file_stats: StatMap,
    pub(super) asts: FxHashMap<(String, usize, u64), Option<Tree>>,
    pub(super) ast_order: Vec<(String, usize, u64)>,
    pub(super) sources: FxHashMap<String, Option<SourceFile>>,
    pub(super) py_imports: FxHashMap<String, Vec<PythonImport>>,
    pub(super) script_specs: FxHashMap<String, Vec<(String, usize)>>,
    pub(super) rust_imports: FxHashMap<String, Vec<RustImport>>,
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

    pub fn exit(&mut self) {
        self.active = false;
        exit_import_cache();
        exit_tsconfig_cache();
        *self = Self::default();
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
            return compute();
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
