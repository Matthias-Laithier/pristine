use std::cell::RefCell;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use rustc_hash::{FxHashMap, FxHashSet};
use serde_json::{Map, Value};

use crate::project::commands::shell::ini::Ini;
use crate::project::repository::makefile::{Makefile, load_makefile};
use crate::project::repository::manifests::{Manifest, reader as manifest_reader};
use crate::project::repository::paths::{basename, relative_display};
use crate::project::repository::tools::Ecosystem;

use super::discovery::{is_container_build_file, manifest_paths, path_text};
pub use super::{discovery::project_files, manifests::SourceReader};

pub const MAKEFILE_NAMES: &[&str] = &["GNUmakefile", "makefile", "Makefile"];
#[derive(Debug)]
pub struct Project {
    pub root: PathBuf,
    pub entries: BTreeSet<String>,
    pub files: Vec<String>,
    pub makefile_path: Option<String>,
    pub makefile: Option<Makefile>,
    #[allow(clippy::struct_field_names)]
    pub python_manifests: Vec<Manifest>,
    pub javascript_manifests: Vec<Manifest>,
    pub rust_manifests: Vec<Manifest>,
    pub reader: SourceReader,
    pub json_cache: RefCell<FxHashMap<String, Map<String, Value>>>,
    pub ini_cache: RefCell<FxHashMap<String, Rc<Ini>>>,
    pub ruff_cache: RefCell<FxHashMap<String, Map<String, Value>>>,
}
impl Project {
    pub fn manifests(&self, ecosystem: Ecosystem) -> &[Manifest] {
        match ecosystem {
            Ecosystem::Python => &self.python_manifests,
            Ecosystem::JavaScript => &self.javascript_manifests,
            Ecosystem::Rust => &self.rust_manifests,
        }
    }
    pub fn shown(&self, relative: &str) -> String {
        let base = path_text(&self.root);
        let cleaned = relative.strip_prefix("./").unwrap_or(relative);
        let full = if relative == "." {
            base
        } else {
            format!("{base}/{cleaned}")
        };
        let current = std::env::current_dir().map_or_else(|_| String::new(), |directory| path_text(&directory));
        relative_display(&full, &current)
    }
    pub fn file_names(&self) -> FxHashSet<String> {
        let mut names: FxHashSet<String> = self.entries.iter().cloned().collect();
        names.extend(self.files.iter().map(|path| basename(path).to_string()));
        names
    }
    pub fn files_named(&self, names: &[&str]) -> Vec<String> {
        self.files
            .iter()
            .filter(|path| names.contains(&basename(path)))
            .cloned()
            .collect()
    }
    pub fn container_build_files(&self) -> Vec<String> {
        self.files
            .iter()
            .filter(|path| is_container_build_file(basename(path)))
            .cloned()
            .collect()
    }
    pub fn root_manifest(&self, ecosystem: Ecosystem) -> Option<&Manifest> {
        let filename = ecosystem.manifest_filename();
        self.manifests(ecosystem)
            .iter()
            .find(|manifest| manifest.path == filename)
    }
}
pub fn load_project(directory: &Path) -> Project {
    let root = fs::canonicalize(directory).unwrap_or_else(|_| directory.to_path_buf());
    let reader = SourceReader::new(root.clone());
    let entries = directory_entries(&root);
    let files = project_files(&root);
    let makefile_path = MAKEFILE_NAMES
        .iter()
        .find(|name| entries.contains(**name))
        .map(|name| (*name).to_string());
    let makefile = makefile_path.as_deref().and_then(|path| load_makefile(&reader, path));
    let python_manifests = read_manifests(&reader, Ecosystem::Python, &entries, &files);
    let javascript_manifests = read_manifests(&reader, Ecosystem::JavaScript, &entries, &files);
    let rust_manifests = read_manifests(&reader, Ecosystem::Rust, &entries, &files);
    Project {
        root,
        entries,
        files,
        makefile_path,
        makefile,
        python_manifests,
        javascript_manifests,
        rust_manifests,
        reader,
        json_cache: RefCell::new(FxHashMap::default()),
        ini_cache: RefCell::new(FxHashMap::default()),
        ruff_cache: RefCell::new(FxHashMap::default()),
    }
}
fn directory_entries(root: &Path) -> BTreeSet<String> {
    let Ok(listing) = fs::read_dir(root) else {
        return BTreeSet::new();
    };
    listing
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().to_string())
        .collect()
}
fn read_manifests(
    reader: &SourceReader,
    ecosystem: Ecosystem,
    entries: &BTreeSet<String>,
    files: &[String],
) -> Vec<Manifest> {
    manifest_paths(ecosystem, entries, files)
        .into_iter()
        .filter_map(|path| read_manifest(reader, ecosystem, &path))
        .collect()
}
fn read_manifest(reader: &SourceReader, ecosystem: Ecosystem, path: &str) -> Option<Manifest> {
    let (_, parse) = manifest_reader(ecosystem);
    let text = reader.text(path)?;
    match parse(path, &text) {
        Ok(manifest) => Some(manifest),
        Err(error) => {
            reader.reject(path, format!("invalid {path}: {error}"));
            None
        }
    }
}
