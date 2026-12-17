//! Repository project loading: entries, discovered files, Makefile and manifests.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::sync::LazyLock;

use regex::Regex;
use rustc_hash::{FxHashMap, FxHashSet};
use serde_json::{Map, Value};
use walkdir::WalkDir;

use crate::project::repository::makefile::{Makefile, load_makefile};
use crate::project::repository::manifests::{Manifest, ManifestParser, reader};
use crate::project::repository::paths::{basename, relative_display};
use crate::project::repository::tools::Ecosystem;
use crate::project::strictness::ini::Ini;

pub const MAKEFILE_NAMES: &[&str] = &["GNUmakefile", "makefile", "Makefile"];
const TEMPLATE_DIRECTORIES: &[&str] = &["template", "templates"];
const VENDORED_DIRECTORIES: &[&str] = &[
    "node_modules",
    "bower_components",
    "vendor",
    "third_party",
    ".venv",
    "venv",
    "site-packages",
    ".mistral",
];
const CACHE_DIRECTORIES: &[&str] = &["__pycache__"];

static CONTAINER_BUILD_FILE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:(?:Dockerfile|Containerfile)(?:\..+)?|.+\.[Dd]ockerfile)$").expect("valid regex")
});

fn ignored_directory(name: &str) -> bool {
    VENDORED_DIRECTORIES.contains(&name) || CACHE_DIRECTORIES.contains(&name)
}

/// Reads project files once and records checked and unchecked relative paths.
#[derive(Debug)]
pub struct SourceReader {
    pub root: PathBuf,
    resolved_root: PathBuf,
    pub checked: RefCell<BTreeSet<String>>,
    pub unchecked: RefCell<BTreeMap<String, String>>,
    cache: RefCell<FxHashMap<String, Option<String>>>,
}

impl SourceReader {
    pub fn new(root: PathBuf) -> Self {
        let resolved_root = fs::canonicalize(&root).unwrap_or_else(|_| root.clone());
        Self {
            root,
            resolved_root,
            checked: RefCell::new(BTreeSet::new()),
            unchecked: RefCell::new(BTreeMap::new()),
            cache: RefCell::new(FxHashMap::default()),
        }
    }

    /// Read a UTF-8 text file, recording it as checked or unchecked.
    pub fn text(&self, relative: &str) -> Option<String> {
        if let Some(cached) = self.cache.borrow().get(relative) {
            return cached.clone();
        }
        match fs::read_to_string(self.root.join(relative)) {
            Ok(content) => {
                self.checked.borrow_mut().insert(relative.to_string());
                self.cache
                    .borrow_mut()
                    .insert(relative.to_string(), Some(content.clone()));
                Some(content)
            }
            Err(error) => {
                self.unchecked
                    .borrow_mut()
                    .insert(relative.to_string(), format!("unreadable: {error}"));
                self.cache.borrow_mut().insert(relative.to_string(), None);
                None
            }
        }
    }

    /// Mark a file as unchecked with an explicit reason.
    pub fn reject(&self, relative: &str, reason: String) {
        self.checked.borrow_mut().remove(relative);
        self.unchecked.borrow_mut().insert(relative.to_string(), reason);
    }

    /// True when the relative path resolves inside the project to a regular file.
    pub fn is_local_file(&self, relative: &str) -> bool {
        let Ok(candidate) = fs::canonicalize(self.root.join(relative)) else {
            return false;
        };
        candidate.starts_with(&self.resolved_root) && candidate.is_file()
    }
}

/// Loaded repository project used by every project check.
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
        }
    }

    /// Display path relative to the current working directory.
    pub fn shown(&self, relative: &str) -> String {
        let base = path_text(&self.root);
        let full = if relative == "." {
            base.clone()
        } else {
            let cleaned = relative.strip_prefix("./").unwrap_or(relative);
            format!("{base}/{cleaned}")
        };
        let current = std::env::current_dir()
            .map(|directory| path_text(&directory))
            .unwrap_or_default();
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
            .filter(|path| CONTAINER_BUILD_FILE.is_match(basename(path)))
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

fn path_text(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn git_ls_files(root: &Path, options: &[&str]) -> Option<Vec<String>> {
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .arg("ls-files")
        .args(options)
        .arg("-z")
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    Some(
        text.split('\0')
            .filter(|name| !name.is_empty())
            .map(str::to_string)
            .collect(),
    )
}

fn kept_project_file(root: &Path, name: &str) -> bool {
    let parts: Vec<&str> = name.split('/').collect();
    if parts.iter().any(|part| TEMPLATE_DIRECTORIES.contains(part)) {
        return false;
    }
    if parts.len() > 1 && parts[..parts.len() - 1].iter().any(|part| ignored_directory(part)) {
        return false;
    }
    root.join(name).is_file()
}

/// Discover project files, preferring the git index when available.
pub fn project_files(root: &Path) -> Vec<String> {
    if let Some(names) = git_ls_files(root, &["--cached", "--others", "--exclude-standard"]) {
        let mut files: Vec<String> = names.into_iter().filter(|name| kept_project_file(root, name)).collect();
        files.sort();
        return files;
    }
    let mut files: Vec<String> = Vec::new();
    let walker = WalkDir::new(root).min_depth(1).into_iter().filter_entry(|entry| {
        let name = entry.file_name().to_string_lossy();
        if name.starts_with('.') || TEMPLATE_DIRECTORIES.contains(&name.as_ref()) {
            return false;
        }
        !(entry.file_type().is_dir() && ignored_directory(&name))
    });
    for entry in walker.flatten() {
        if !entry.file_type().is_file() {
            continue;
        }
        let Ok(relative) = entry.path().strip_prefix(root) else {
            continue;
        };
        files.push(path_text(relative));
    }
    files.sort();
    files
}

fn manifest_paths(ecosystem: Ecosystem, entries: &BTreeSet<String>, files: &[String]) -> Vec<String> {
    let filename = ecosystem.manifest_filename();
    let mut paths: BTreeSet<String> = files
        .iter()
        .filter(|path| basename(path) == filename)
        .cloned()
        .collect();
    if entries.contains(filename) {
        paths.insert(filename.to_string());
    }
    paths.into_iter().collect()
}

fn read_manifest(reader: &SourceReader, ecosystem: Ecosystem, path: &str) -> Option<Manifest> {
    let (_, parse) = reader_for(ecosystem);
    let text = reader.text(path)?;
    match parse(path, &text) {
        Ok(manifest) => Some(manifest),
        Err(error) => {
            reader.reject(path, format!("invalid {path}: {error}"));
            None
        }
    }
}

fn reader_for(ecosystem: Ecosystem) -> (&'static str, ManifestParser) {
    reader(ecosystem)
}

/// Load the project rooted at `directory`.
pub fn load_project(directory: &Path) -> Project {
    let root = fs::canonicalize(directory).unwrap_or_else(|_| directory.to_path_buf());
    let reader = SourceReader::new(root.clone());
    let entries: BTreeSet<String> = fs::read_dir(&root)
        .map(|scanned| {
            scanned
                .flatten()
                .map(|entry| entry.file_name().to_string_lossy().to_string())
                .collect()
        })
        .unwrap_or_default();
    let files = project_files(&root);
    let makefile_path = MAKEFILE_NAMES
        .iter()
        .find(|name| entries.contains(**name))
        .map(|name| (*name).to_string());
    let makefile = makefile_path.as_deref().and_then(|path| load_makefile(&reader, path));
    let python_manifests = manifest_paths(Ecosystem::Python, &entries, &files)
        .into_iter()
        .filter_map(|path| read_manifest(&reader, Ecosystem::Python, &path))
        .collect();
    let javascript_manifests = manifest_paths(Ecosystem::JavaScript, &entries, &files)
        .into_iter()
        .filter_map(|path| read_manifest(&reader, Ecosystem::JavaScript, &path))
        .collect();
    Project {
        root,
        entries,
        files,
        makefile_path,
        makefile,
        python_manifests,
        javascript_manifests,
        reader,
        json_cache: RefCell::new(FxHashMap::default()),
        ini_cache: RefCell::new(FxHashMap::default()),
        ruff_cache: RefCell::new(FxHashMap::default()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::tests_support::TempProject;

    #[test]
    fn loading_collects_entries_files_and_manifests() {
        let project = TempProject::new();
        project.write("Makefile", "dev:\n\t./run\n");
        project.write("package.json", "{\"engines\":{\"node\":\"22\"}}");
        project.write("web/package.json", "{\"engines\":{\"node\":\"22\"}}");
        project.write("node_modules/x/package.json", "{}");
        project.write("template/Makefile", "dev:\n");
        let loaded = load_project(&project.path());
        assert!(loaded.entries.contains("Makefile"));
        assert!(loaded.files.contains(&"web/package.json".to_string()));
        assert!(!loaded.files.iter().any(|path| path.starts_with("node_modules")));
        assert!(!loaded.files.iter().any(|path| path.starts_with("template")));
        assert_eq!(loaded.makefile_path.as_deref(), Some("Makefile"));
        assert_eq!(loaded.javascript_manifests.len(), 2);
        assert!(loaded.root_manifest(Ecosystem::JavaScript).is_some());
    }

    #[test]
    fn invalid_manifest_is_unchecked() {
        let project = TempProject::new();
        project.write("package.json", "{");
        let loaded = load_project(&project.path());
        assert!(loaded.javascript_manifests.is_empty());
        let unchecked = loaded.reader.unchecked.borrow();
        assert!(
            unchecked
                .get("package.json")
                .is_some_and(|reason| reason.starts_with("invalid package.json"))
        );
        assert!(!loaded.reader.checked.borrow().contains("package.json"));
    }
}
