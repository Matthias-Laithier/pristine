use rustc_hash::FxHashMap;

use super::source_files;
use crate::imports::edges::{ImportEdge, SourceFile};
use crate::imports::graph_cache::{GraphEdgeCache, ResolutionMode, ResolvedGraphEdges};
use crate::imports::python_statements::PythonImport;
use crate::imports::repository::graph::{build_import_graph_arc_at, enter_shared_graph_session, seed_graph_cache_root};
use crate::imports::tests::TempDir;

fn python_fixture(label: &str) -> (TempDir, Vec<SourceFile>, FxHashMap<String, Vec<PythonImport>>) {
    let repo = TempDir::new_repo(label);
    repo.write("pkg/__init__.py", "");
    repo.write("pkg/a.py", "import pkg.b\n");
    repo.write("pkg/b.py", "x = 1\n");
    let files = source_files(&["pkg/__init__.py", "pkg/a.py", "pkg/b.py"]);
    let imports = FxHashMap::from_iter([
        ("pkg/__init__.py".into(), Vec::new()),
        ("pkg/a.py".into(), vec![PythonImport::bare(1, 0, "pkg.b")]),
        ("pkg/b.py".into(), Vec::new()),
    ]);
    (repo, files, imports)
}

fn resolve_python_only(
    cache: &mut GraphEdgeCache,
    files: &[SourceFile],
    imports: &FxHashMap<String, Vec<PythonImport>>,
) -> ResolvedGraphEdges {
    cache.resolve_all(files, imports, &[], &FxHashMap::default(), &[], &FxHashMap::default())
}

#[test]
fn fingerprint_mismatch_and_corrupt_store_recover() {
    let (repo, files, imports) = python_fixture("graph-cache-corrupt");
    let root = repo.path();
    let cache_dir = repo.0.join("cache");

    let mut initial = GraphEdgeCache::open_in(cache_dir.clone(), &repo.0, &root, &root, "fp-v1");
    let _ = resolve_python_only(&mut initial, &files, &imports);
    let store_path = initial.store_path().to_path_buf();
    assert!(store_path.is_file());
    assert!(cache_dir.join(".gitignore").is_file());

    let mut mismatched = GraphEdgeCache::open_in(cache_dir.clone(), &repo.0, &root, &root, "fp-v2");
    let r_fp = resolve_python_only(&mut mismatched, &files, &imports);
    assert_eq!(r_fp.stats.python.mode, ResolutionMode::Fallback);

    std::fs::write(&store_path, b"not-valid-bincode").expect("corrupt store");
    let mut recovered = GraphEdgeCache::open_in(cache_dir.clone(), &repo.0, &root, &root, "fp-v2");
    let r_corrupt = resolve_python_only(&mut recovered, &files, &imports);
    assert_eq!(r_corrupt.stats.python.mode, ResolutionMode::Fallback);
    assert!(r_corrupt.edges.contains(&ImportEdge::new("pkg/a.py", "pkg/b.py", 1)));

    let other_cwd = GraphEdgeCache::open_in(cache_dir, &repo.0, &root, &format!("{root}/pkg"), "fp-v2");
    assert_ne!(other_cwd.store_path(), store_path.as_path());
}

#[test]
fn session_preserves_no_cache_and_persists_when_cache_root_seeded() {
    let (repo, _, _) = python_fixture("graph-cache-session");
    let root = repo.path();
    let cache_dir = repo.0.join(".pristine_cache");

    {
        let _session = enter_shared_graph_session();
        let uncached = build_import_graph_arc_at(&[String::from(".")], &root);
        assert!(uncached.edges.contains(&ImportEdge::new("pkg/a.py", "pkg/b.py", 1)));
    }
    assert!(!cache_dir.exists());

    {
        let _session = enter_shared_graph_session();
        seed_graph_cache_root(&repo.0);
        let cached = build_import_graph_arc_at(&[String::from(".")], &root);
        assert!(cached.edges.contains(&ImportEdge::new("pkg/a.py", "pkg/b.py", 1)));
    }
    let has_store = std::fs::read_dir(&cache_dir)
        .ok()
        .into_iter()
        .flatten()
        .flatten()
        .any(|entry| entry.file_name().to_string_lossy().starts_with("graph-edges-"));
    assert!(has_store);
}
