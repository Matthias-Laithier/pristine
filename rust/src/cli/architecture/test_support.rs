use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use super::graph::{ArchitectureBackend, ImportEdge, ImportGraph};

static NEXT_DIR: AtomicU64 = AtomicU64::new(0);

pub(crate) struct TestDir(PathBuf);

impl TestDir {
    pub(crate) fn new() -> Self {
        let sequence = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("pristine-architecture-test-{}-{sequence}", std::process::id()));
        if path.exists() {
            fs::remove_dir_all(&path).expect("clear stale test directory");
        }
        fs::create_dir_all(path.join(".git")).expect("create test repository");
        Self(path)
    }

    pub(crate) fn path(&self) -> &Path {
        &self.0
    }

    pub(crate) fn write(&self, relative: &str, contents: &str) {
        let path = self.0.join(relative);
        fs::create_dir_all(path.parent().expect("file parent")).expect("create parent");
        fs::write(path, contents).expect("write fixture");
    }

    pub(crate) fn absolute(&self, relative: &str) -> String {
        self.0.join(relative).to_string_lossy().into_owned()
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub(crate) struct FakeBackend {
    pub(crate) files: Vec<String>,
    pub(crate) edges: Vec<ImportEdge>,
    pub(crate) changed: Option<Vec<String>>,
    pub(crate) root: PathBuf,
    pub(crate) discoveries: Mutex<Vec<(Vec<PathBuf>, Vec<String>)>>,
}

impl FakeBackend {
    pub(crate) fn new(files: Vec<String>, edges: Vec<ImportEdge>) -> Self {
        Self {
            files,
            edges,
            changed: None,
            root: PathBuf::from("."),
            discoveries: Mutex::new(Vec::new()),
        }
    }

    pub(crate) fn with_changed(mut self, changed: Vec<String>) -> Self {
        self.changed = Some(changed);
        self
    }

    pub(crate) fn with_root(mut self, root: PathBuf) -> Self {
        self.root = root;
        self
    }
}

impl ArchitectureBackend for FakeBackend {
    fn discover_files(&self, paths: &[PathBuf], excludes: &[String]) -> Vec<String> {
        self.discoveries
            .lock()
            .expect("discovery log")
            .push((paths.to_vec(), excludes.to_vec()));
        if paths.len() == 1 && !paths[0].is_dir() {
            return vec![paths[0].to_string_lossy().into_owned()];
        }
        self.files.clone()
    }

    fn import_graph(&self, paths: &[String]) -> ImportGraph {
        ImportGraph {
            sources: paths.iter().cloned().chain(self.files.iter().cloned()).collect(),
            edges: self.edges.clone(),
        }
    }

    fn discover_changed_files(
        &self,
        paths: &[PathBuf],
        excludes: &[String],
        _diff: Option<&str>,
    ) -> Option<Vec<String>> {
        self.discoveries
            .lock()
            .expect("discovery log")
            .push((paths.to_vec(), excludes.to_vec()));
        self.changed.clone()
    }

    fn workspace_root(&self, _paths: &[PathBuf]) -> PathBuf {
        self.root.clone()
    }
}

pub(crate) fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|item| (*item).to_string()).collect()
}

pub(crate) fn edge(source: &str, target: &str) -> ImportEdge {
    ImportEdge::new(source, target, 1)
}
