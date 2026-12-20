use rustc_hash::FxHashMap;

use super::source_files;
use crate::imports::edges::{ImportEdge, SourceFile};
use crate::imports::graph_cache::{GraphEdgeCache, ResolutionMode, ResolvedGraphEdges};
use crate::imports::python_statements::PythonImport;
use crate::imports::rust_imports::RustImport;
use crate::imports::tests::TempDir;

struct TsConfigFixture {
    repo: TempDir,
    root: String,
    py_files: Vec<SourceFile>,
    py_imports: FxHashMap<String, Vec<PythonImport>>,
    sc_files: Vec<SourceFile>,
    sc_imports: FxHashMap<String, Vec<(String, usize)>>,
}

fn write_tsconfig_repo(label: &str) -> TempDir {
    let repo = TempDir::new_repo(label);
    repo.write(
        "tsconfig.base.json",
        r#"{"compilerOptions":{"baseUrl":".","paths":{"@alias/*":["src/v1/*"]}}}"#,
    );
    repo.write("tsconfig.json", r#"{"extends":"./tsconfig.base"}"#);
    repo.write("src/app/main.ts", "");
    repo.write("src/rel/only_rel.ts", "");
    repo.write("src/v1/mod.ts", "");
    repo.write("src/v2/mod.ts", "");
    repo
}

impl TsConfigFixture {
    fn new(label: &str) -> Self {
        let repo = write_tsconfig_repo(label);
        let root = repo.path();
        Self {
            repo,
            root,
            py_files: source_files(&["pkg/__init__.py", "pkg/a.py"]),
            py_imports: FxHashMap::from_iter([("pkg/__init__.py".into(), Vec::new()), ("pkg/a.py".into(), Vec::new())]),
            sc_files: source_files(&[
                "src/app/main.ts",
                "src/rel/only_rel.ts",
                "src/v1/mod.ts",
                "src/v2/mod.ts",
            ]),
            sc_imports: FxHashMap::from_iter([
                ("src/app/main.ts".into(), vec![("@alias/mod".into(), 1)]),
                ("src/rel/only_rel.ts".into(), vec![("../v1/mod".into(), 1)]),
                ("src/v1/mod.ts".into(), Vec::new()),
                ("src/v2/mod.ts".into(), Vec::new()),
            ]),
        }
    }

    fn resolve(&self) -> ResolvedGraphEdges {
        let mut cache =
            GraphEdgeCache::open_in(self.repo.0.join("cache"), &self.repo.0, &self.root, &self.root, "fp-v1");
        cache.resolve_all(
            &self.py_files,
            &self.py_imports,
            &self.sc_files,
            &self.sc_imports,
            &[],
            &FxHashMap::<String, Vec<RustImport>>::default(),
        )
    }
}

#[test]
fn tsconfig_extends_and_closer_override_invalidate_scripts_only() {
    let fixture = TsConfigFixture::new("graph-cache-tsconfig");
    let v1 = ImportEdge::new("src/app/main.ts", "src/v1/mod.ts", 1);
    let v2 = ImportEdge::new("src/app/main.ts", "src/v2/mod.ts", 1);
    assert!(fixture.resolve().edges.contains(&v1));

    fixture.repo.write(
        "tsconfig.base.json",
        r#"{"compilerOptions":{"baseUrl":".","paths":{"@alias/*":["src/v2/*"]}}}"#,
    );
    let after_base = fixture.resolve();
    assert_eq!(after_base.stats.scripts.mode, ResolutionMode::Fallback);
    assert_eq!(after_base.stats.python.mode, ResolutionMode::FullHit);
    assert!(after_base.edges.contains(&v2));

    fixture.repo.write(
        "src/app/tsconfig.json",
        r#"{"compilerOptions":{"baseUrl":"../..","paths":{"@alias/*":["src/v1/*"]}}}"#,
    );
    let after_override = fixture.resolve();
    assert_eq!(after_override.stats.scripts.mode, ResolutionMode::Fallback);
    assert!(after_override.edges.contains(&v1));
}

#[test]
fn incremental_alias_merges_probes_and_git_boundary_invalidates() {
    let mut fixture = TsConfigFixture::new("graph-cache-git-boundary");
    let _ = fixture.resolve();

    fixture
        .sc_imports
        .insert("src/rel/only_rel.ts".into(), vec![("@alias/mod".into(), 2)]);
    let after_alias = fixture.resolve();
    assert_eq!(after_alias.stats.scripts.mode, ResolutionMode::Incremental);
    assert_eq!(after_alias.stats.scripts.reused_peers, 3);
    assert!(
        after_alias
            .edges
            .contains(&ImportEdge::new("src/rel/only_rel.ts", "src/v1/mod.ts", 2))
    );

    std::fs::create_dir_all(fixture.repo.0.join("src/rel/.git")).expect("create nested .git");
    let after_git = fixture.resolve();
    assert_eq!(after_git.stats.scripts.mode, ResolutionMode::Fallback);
    assert!(!after_git.edges.iter().any(|edge| edge.source == "src/rel/only_rel.ts"));
}

#[cfg(unix)]
fn write_symlink_repo() -> TempDir {
    use std::os::unix::fs::symlink;

    let repo = TempDir::new_repo("graph-cache-symlink");
    repo.write(
        "target_a/tsconfig.json",
        r#"{"compilerOptions":{"baseUrl":"..","paths":{"@x/*":["src/a/*"]}}}"#,
    );
    repo.write(
        "target_b/tsconfig.json",
        r#"{"compilerOptions":{"baseUrl":"..","paths":{"@x/*":["src/b/*"]}}}"#,
    );
    repo.write("src/a/mod.ts", "");
    repo.write("src/b/mod.ts", "");
    symlink(repo.0.join("target_a"), repo.0.join("linked")).expect("symlink a");
    repo
}

#[cfg(unix)]
fn resolve_symlink_edges(repo: &TempDir) -> ResolvedGraphEdges {
    let root = repo.path();
    let sc_files = source_files(&["linked/app.ts", "src/a/mod.ts", "src/b/mod.ts"]);
    let sc_imports = FxHashMap::from_iter([
        ("linked/app.ts".into(), vec![("@x/mod".into(), 1)]),
        ("src/a/mod.ts".into(), Vec::new()),
        ("src/b/mod.ts".into(), Vec::new()),
    ]);
    let mut cache = GraphEdgeCache::open_in(repo.0.join("cache"), &repo.0, &root, &root, "fp-v1");
    cache.resolve_all(
        &[],
        &FxHashMap::default(),
        &sc_files,
        &sc_imports,
        &[],
        &FxHashMap::default(),
    )
}

#[cfg(unix)]
#[test]
fn symlink_retarget_invalidates_script_edges() {
    use std::os::unix::fs::symlink;

    let repo = write_symlink_repo();
    let r1 = resolve_symlink_edges(&repo);
    assert!(r1.edges.contains(&ImportEdge::new("linked/app.ts", "src/a/mod.ts", 1)));

    let link = repo.0.join("linked");
    std::fs::remove_file(&link).expect("remove symlink");
    symlink(repo.0.join("target_b"), &link).expect("symlink b");

    let r2 = resolve_symlink_edges(&repo);
    assert_eq!(r2.stats.scripts.mode, ResolutionMode::Fallback);
    assert!(r2.edges.contains(&ImportEdge::new("linked/app.ts", "src/b/mod.ts", 1)));
}
