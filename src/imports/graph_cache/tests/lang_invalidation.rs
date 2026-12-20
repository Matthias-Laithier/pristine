use std::path::PathBuf;

use rustc_hash::FxHashMap;

use super::source_files;
use crate::imports::edges::{ImportEdge, SourceFile};
use crate::imports::graph_cache::{GraphEdgeCache, ResolutionMode, ResolvedGraphEdges};
use crate::imports::python_statements::PythonImport;
use crate::imports::rust_imports::RustImport;
use crate::imports::tests::{TempDir, rust_import};

struct RestoreCwd(PathBuf);

impl Drop for RestoreCwd {
    fn drop(&mut self) {
        let _ = std::env::set_current_dir(&self.0);
    }
}

struct PyRsFixture {
    repo: TempDir,
    root: String,
    py_files: Vec<SourceFile>,
    py_imports: FxHashMap<String, Vec<PythonImport>>,
    rs_files: Vec<SourceFile>,
    rs_imports: FxHashMap<String, Vec<RustImport>>,
}

impl PyRsFixture {
    fn new(label: &str) -> Self {
        let repo = TempDir::new_repo(label);
        repo.write("ns/pkg/a.py", "");
        repo.write("ns/pkg/b.py", "");
        repo.write("crate_a/src/lib.rs", "");
        repo.write("crate_a/src/helper.rs", "");
        let root = repo.path();
        Self {
            repo,
            root,
            py_files: source_files(&["ns/pkg/a.py", "ns/pkg/b.py"]),
            py_imports: FxHashMap::from_iter([("ns/pkg/a.py".into(), Vec::new()), ("ns/pkg/b.py".into(), Vec::new())]),
            rs_files: source_files(&["crate_a/src/lib.rs", "crate_a/src/helper.rs"]),
            rs_imports: FxHashMap::from_iter([
                ("crate_a/src/lib.rs".into(), vec![rust_import(1, "helper", true, false)]),
                (
                    "crate_a/src/helper.rs".into(),
                    vec![rust_import(1, "crate::Thing", false, false)],
                ),
            ]),
        }
    }

    fn resolve(&self) -> ResolvedGraphEdges {
        let mut cache =
            GraphEdgeCache::open_in(self.repo.0.join("cache"), &self.repo.0, &self.root, &self.root, "fp-v1");
        cache.resolve_all(
            &self.py_files,
            &self.py_imports,
            &[],
            &FxHashMap::default(),
            &self.rs_files,
            &self.rs_imports,
        )
    }
}

#[test]
fn python_namespace_and_rust_cargo_probes_invalidate_independently() {
    let mut fixture = PyRsFixture::new("graph-cache-py-rs");
    let _cwd_lock = crate::TEST_CWD_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let prev = std::env::current_dir().expect("cwd");
    std::env::set_current_dir(&fixture.root).expect("enter repo");
    let _restore = RestoreCwd(prev);

    let _ = fixture.resolve();

    fixture
        .py_imports
        .insert("ns/pkg/a.py".into(), vec![PythonImport::bare(1, 0, "ns.pkg.b")]);
    let after_namespace = fixture.resolve();
    assert_eq!(after_namespace.stats.python.mode, ResolutionMode::Fallback);
    assert_eq!(after_namespace.stats.rust.mode, ResolutionMode::FullHit);
    assert!(
        after_namespace
            .edges
            .contains(&ImportEdge::new("ns/pkg/a.py", "ns/pkg/b.py", 1))
    );

    fixture.repo.write(
        "crate_a/Cargo.toml",
        "[package]\nname = \"crate_a\"\nversion = \"0.1.0\"\n",
    );
    let after_cargo = fixture.resolve();
    assert_eq!(after_cargo.stats.python.mode, ResolutionMode::FullHit);
    assert_eq!(after_cargo.stats.rust.mode, ResolutionMode::Fallback);
}
