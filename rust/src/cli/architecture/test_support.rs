use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::cli::architecture::types::{ArchitectureBackend, ImportEdge, ImportGraph};
use crate::contract::Contract;

static NEXT_DIR: AtomicU64 = AtomicU64::new(0);

pub(crate) struct TestDir(PathBuf);

impl TestDir {
    pub(crate) fn new() -> Self {
        let sequence = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
        let name = format!("pristine-architecture-test-{}-{sequence}", std::process::id());
        let path = std::env::temp_dir().join(name);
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

    fn record(&self, paths: &[PathBuf], excludes: &[String]) {
        let entry = (paths.to_vec(), excludes.to_vec());
        self.discoveries.lock().expect("discovery log").push(entry);
    }
}

impl ArchitectureBackend for FakeBackend {
    fn discover_files(&self, paths: &[PathBuf], excludes: &[String]) -> Vec<String> {
        self.record(paths, excludes);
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
        self.record(paths, excludes);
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

fn write_files(temp: &TestDir, files: &[&str], pairs: &[(&str, &str)]) -> (Vec<String>, Vec<ImportEdge>) {
    for file in files {
        temp.write(file, "VALUE = 1\n");
    }
    let edges = pairs
        .iter()
        .map(|(s, t)| edge(&temp.absolute(s), &temp.absolute(t)))
        .collect();
    (files.iter().map(|file| temp.absolute(file)).collect(), edges)
}

pub(crate) fn write_atlas_sample(temp: &TestDir) -> (Vec<String>, Vec<ImportEdge>) {
    let files = [
        "api/routes.py",
        "services/user.py",
        "domain/model.py",
        "alpha/one.py",
        "beta/two.py",
        "tests/test_model.py",
    ];
    let pairs = [
        ("api/routes.py", "services/user.py"),
        ("api/routes.py", "domain/model.py"),
        ("services/user.py", "domain/model.py"),
        ("alpha/one.py", "beta/two.py"),
        ("beta/two.py", "alpha/one.py"),
        ("tests/test_model.py", "domain/model.py"),
    ];
    write_files(temp, &files, &pairs)
}

pub(crate) fn layered_contract() -> Contract {
    Contract {
        source_path: Some("pristine.toml".to_string()),
        layers: strings(&["api", "services", "domain"]),
        ..Contract::default()
    }
}

pub(crate) fn contract_backend(temp: &TestDir) -> FakeBackend {
    let files = [
        "src/api/routes.py",
        "src/domain/user.py",
        "src/features/auth/login.py",
        "src/features/billing/invoice.py",
        "generated/schema.py",
    ];
    let pairs = [("src/api/routes.py", "src/domain/user.py")];
    let (files, edges) = write_files(temp, &files, &pairs);
    FakeBackend::new(files, edges)
}

pub(crate) fn impact_sample() -> (Vec<String>, BTreeSet<String>, Vec<ImportEdge>) {
    let touched = strings(&["pkg/core/base.py"]);
    let sources = strings(&[
        "pkg/__init__.py",
        "pkg/core/base.py",
        "pkg/services/worker.py",
        "pkg/api/handler.py",
        "pkg/other/leaf.py",
        "tests/test_handler.py",
    ])
    .into_iter()
    .collect();
    let edges = vec![
        edge("pkg/services/worker.py", "pkg/core/base.py"),
        edge("pkg/api/handler.py", "pkg/services/worker.py"),
        edge("tests/test_handler.py", "pkg/api/handler.py"),
    ];
    (touched, sources, edges)
}

pub(crate) fn absolute_impact_sample(temp: &TestDir) -> (Vec<String>, BTreeSet<String>, Vec<ImportEdge>) {
    let (touched, sources, edges) = impact_sample();
    for path in &sources {
        temp.write(path, "VALUE = 1\n");
    }
    let touched = touched.iter().map(|path| temp.absolute(path)).collect();
    let sources = sources.iter().map(|path| temp.absolute(path)).collect();
    let edges = edges
        .iter()
        .map(|edge| ImportEdge::new(temp.absolute(&edge.source), temp.absolute(&edge.target), edge.line))
        .collect();
    (touched, sources, edges)
}
