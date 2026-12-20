mod boundaries;
mod invalidation;
mod lang_invalidation;
mod regressions;

use rustc_hash::FxHashMap;

use super::{GraphEdgeCache, ResolutionMode, ResolvedGraphEdges};
use crate::imports::edges::{ImportEdge, SourceFile};
use crate::imports::python_imports::read_all_python_edges;
use crate::imports::python_statements::PythonImport;
use crate::imports::rust_imports::{RustImport, read_rust_split_edges};
use crate::imports::script_imports::edges::read_script_edges_with_current;
use crate::imports::tests::{TempDir, rust_import};

pub(super) struct MultiLangFixture {
    pub repo: TempDir,
    pub root: String,
    pub py_files: Vec<SourceFile>,
    pub py_imports: FxHashMap<String, Vec<PythonImport>>,
    pub sc_files: Vec<SourceFile>,
    pub sc_imports: FxHashMap<String, Vec<(String, usize)>>,
    pub rs_files: Vec<SourceFile>,
    pub rs_imports: FxHashMap<String, Vec<RustImport>>,
}

pub(super) fn sorted_edges(mut edges: Vec<ImportEdge>) -> Vec<ImportEdge> {
    edges.sort();
    edges
}

pub(super) fn source_files(paths: &[&str]) -> Vec<SourceFile> {
    paths.iter().map(|path| SourceFile::lazy(*path)).collect()
}

fn default_python() -> (Vec<SourceFile>, FxHashMap<String, Vec<PythonImport>>) {
    let files = source_files(&["pkg/__init__.py", "pkg/a.py", "pkg/b.py", "pkg/c.py"]);
    let imports = FxHashMap::from_iter([
        ("pkg/__init__.py".into(), Vec::new()),
        ("pkg/a.py".into(), vec![PythonImport::bare(1, 0, "pkg.b")]),
        ("pkg/b.py".into(), vec![PythonImport::bare(2, 0, "pkg.c")]),
        ("pkg/c.py".into(), Vec::new()),
    ]);
    (files, imports)
}

type ScriptImports = FxHashMap<String, Vec<(String, usize)>>;

fn default_scripts() -> (Vec<SourceFile>, ScriptImports) {
    let files = source_files(&["src/a.ts", "src/b.ts", "src/lib/util.ts", "src/lib/other.ts"]);
    let imports = FxHashMap::from_iter([
        ("src/a.ts".into(), vec![("@lib/util".into(), 1)]),
        ("src/b.ts".into(), vec![("./lib/other".into(), 3)]),
        ("src/lib/util.ts".into(), Vec::new()),
        ("src/lib/other.ts".into(), Vec::new()),
    ]);
    (files, imports)
}

fn default_rust() -> (Vec<SourceFile>, FxHashMap<String, Vec<RustImport>>) {
    let files = source_files(&["src/lib.rs", "src/alpha.rs", "src/beta.rs"]);
    let imports = FxHashMap::from_iter([
        (
            "src/lib.rs".into(),
            vec![
                rust_import(1, "alpha", true, false),
                rust_import(2, "beta", true, false),
            ],
        ),
        (
            "src/alpha.rs".into(),
            vec![rust_import(4, "crate::beta::Item", false, false)],
        ),
        ("src/beta.rs".into(), Vec::new()),
    ]);
    (files, imports)
}

impl MultiLangFixture {
    fn new(label: &str) -> Self {
        let repo = TempDir::new_repo(label);
        repo.write(
            "tsconfig.json",
            r#"{"compilerOptions":{"baseUrl":".","paths":{"@lib/*":["src/lib/*"]}}}"#,
        );
        repo.write("Cargo.toml", "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n");
        let root = repo.path();
        let (py_files, py_imports) = default_python();
        let (sc_files, sc_imports) = default_scripts();
        let (rs_files, rs_imports) = default_rust();
        Self {
            repo,
            root,
            py_files,
            py_imports,
            sc_files,
            sc_imports,
            rs_files,
            rs_imports,
        }
    }

    fn resolve(&self, fingerprint: &str) -> ResolvedGraphEdges {
        let _cwd_lock = crate::TEST_CWD_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut cache = GraphEdgeCache::open_in(
            self.repo.0.join("cache"),
            &self.repo.0,
            &self.root,
            &self.root,
            fingerprint,
        );
        cache.resolve_all(
            &self.py_files,
            &self.py_imports,
            &self.sc_files,
            &self.sc_imports,
            &self.rs_files,
            &self.rs_imports,
        )
    }

    fn uncached_edges(&self) -> (Vec<ImportEdge>, Vec<ImportEdge>) {
        let mut edges = read_all_python_edges(&self.py_files, Some(&self.py_imports));
        edges.extend(read_script_edges_with_current(
            &self.sc_files,
            Some(&self.sc_imports),
            Some(&self.root),
        ));
        let (use_edges, mod_edges) = read_rust_split_edges(&self.rs_files, &self.rs_imports);
        edges.extend(use_edges);
        (sorted_edges(edges), mod_edges)
    }
}

#[test]
fn warm_full_hit_reuses_all_languages() {
    let fixture = MultiLangFixture::new("graph-cache-warm");
    let cold = fixture.resolve("fp-v1");
    assert_eq!(cold.stats.python.mode, ResolutionMode::Fallback);
    assert_eq!(cold.stats.scripts.mode, ResolutionMode::Fallback);
    assert_eq!(cold.stats.rust.mode, ResolutionMode::Fallback);
    assert!(cold.stats.saved);

    let warm = fixture.resolve("fp-v1");
    assert_eq!(warm.stats.python.mode, ResolutionMode::FullHit);
    assert_eq!(warm.stats.scripts.mode, ResolutionMode::FullHit);
    assert_eq!(warm.stats.rust.mode, ResolutionMode::FullHit);
    assert_eq!(warm.stats.python.reused_peers, 4);
    assert_eq!(warm.stats.scripts.reused_peers, 4);
    assert_eq!(warm.stats.rust.reused_peers, 3);
    assert!(!warm.stats.saved);
    assert_eq!(sorted_edges(cold.edges), sorted_edges(warm.edges));
    assert_eq!(cold.rust_mod_edges, warm.rust_mod_edges);
}

#[test]
fn incremental_run_reuses_unchanged_peers_and_matches_uncached() {
    let mut fixture = MultiLangFixture::new("graph-cache-inc");
    let _ = fixture.resolve("fp-v1");

    fixture
        .py_imports
        .insert("pkg/a.py".into(), vec![PythonImport::bare(5, 0, "pkg.c")]);
    fixture
        .sc_imports
        .insert("src/a.ts".into(), vec![("@lib/other".into(), 9)]);
    fixture.rs_imports.insert(
        "src/alpha.rs".into(),
        vec![rust_import(8, "crate::lib_item", false, false)],
    );

    let incremental = fixture.resolve("fp-v1");
    assert_eq!(incremental.stats.python.mode, ResolutionMode::Incremental);
    assert_eq!(incremental.stats.python.reused_peers, 3);
    assert_eq!(incremental.stats.python.resolved_files, 1);
    assert_eq!(incremental.stats.scripts.mode, ResolutionMode::Incremental);
    assert_eq!(incremental.stats.scripts.reused_peers, 3);
    assert_eq!(incremental.stats.scripts.resolved_files, 1);
    assert_eq!(incremental.stats.rust.mode, ResolutionMode::Incremental);
    assert_eq!(incremental.stats.rust.reused_peers, 2);
    assert_eq!(incremental.stats.rust.resolved_files, 1);
    assert!(incremental.stats.saved);

    let (expected_edges, expected_mod) = fixture.uncached_edges();
    assert_eq!(sorted_edges(incremental.edges), expected_edges);
    assert_eq!(incremental.rust_mod_edges, expected_mod);
}
