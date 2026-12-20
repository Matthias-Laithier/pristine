use rustc_hash::FxHashMap;

use super::{MultiLangFixture, source_files};
use crate::imports::edges::ImportEdge;
use crate::imports::graph_cache::{GraphEdgeCache, ResolutionMode, ResolvedGraphEdges};
use crate::imports::tests::TempDir;

#[cfg(unix)]
fn write_cycle_symlink_repo() -> TempDir {
    use std::os::unix::fs::symlink;

    let repo = TempDir::new_repo("graph-cache-cycle-symlink");
    repo.write("tsconfig.json", r#"{"extends":"./cycle_link.json"}"#);
    repo.write(
        "real_base.json",
        r#"{"compilerOptions":{"baseUrl":".","paths":{"@alias/*":["src/*"]}}}"#,
    );
    repo.write("src/a.ts", "");
    repo.write("src/b.ts", "");
    symlink(repo.0.join("tsconfig.json"), repo.0.join("cycle_link.json")).expect("cycle symlink");
    repo
}

#[cfg(unix)]
fn resolve_cycle_repo(repo: &TempDir) -> ResolvedGraphEdges {
    let root = repo.path();
    let sc_files = source_files(&["src/a.ts", "src/b.ts"]);
    let sc_imports = FxHashMap::from_iter([
        ("src/a.ts".into(), vec![("@alias/b".into(), 1)]),
        ("src/b.ts".into(), vec![("@alias/a".into(), 1)]),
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
fn symlinked_tsconfig_extends_cycle_does_not_cache_stale_edges() {
    use std::os::unix::fs::symlink;

    let repo = write_cycle_symlink_repo();
    let initial = resolve_cycle_repo(&repo);
    assert!(initial.edges.is_empty());
    assert!(!initial.stats.saved);

    let link = repo.0.join("cycle_link.json");
    std::fs::remove_file(&link).expect("remove cycle link");
    symlink(repo.0.join("real_base.json"), &link).expect("retarget to real_base");

    let after = resolve_cycle_repo(&repo);
    assert_eq!(after.stats.scripts.mode, ResolutionMode::Fallback);
    assert!(after.edges.contains(&ImportEdge::new("src/a.ts", "src/b.ts", 1)));
    assert!(after.edges.contains(&ImportEdge::new("src/b.ts", "src/a.ts", 1)));
    assert!(after.stats.saved);
}

fn open_cache(fixture: &MultiLangFixture) -> GraphEdgeCache {
    GraphEdgeCache::open_in(
        fixture.repo.0.join("cache"),
        &fixture.repo.0,
        &fixture.root,
        &fixture.root,
        "fp-v1",
    )
}

#[test]
fn unchanged_config_metadata_cannot_mask_a_different_cached_hash() {
    let fixture = MultiLangFixture::new("graph-cache-config-hash");
    assert!(fixture.resolve("fp-v1").stats.saved);
    let mut cache = open_cache(&fixture);
    let scripts = cache.store.scripts.as_mut().unwrap();
    scripts.probes.config_files[0].content_hash = [0; 32];
    let result = cache.resolve_all(
        &[],
        &FxHashMap::default(),
        &fixture.sc_files,
        &fixture.sc_imports,
        &[],
        &FxHashMap::default(),
    );
    assert_eq!(result.stats.scripts.mode, ResolutionMode::Fallback);
    assert!(result.stats.saved);
}

#[test]
fn independent_writers_merge_languages_from_the_latest_store() {
    let fixture = MultiLangFixture::new("graph-cache-writers");
    let mut first = open_cache(&fixture);
    let mut second = open_cache(&fixture);
    let empty_rust = FxHashMap::default();
    let python = first.resolve_all(
        &fixture.py_files,
        &fixture.py_imports,
        &[],
        &FxHashMap::default(),
        &[],
        &empty_rust,
    );
    let scripts = second.resolve_all(
        &[],
        &FxHashMap::default(),
        &fixture.sc_files,
        &fixture.sc_imports,
        &[],
        &empty_rust,
    );
    assert!(python.stats.saved && scripts.stats.saved);
    let merged = fixture.resolve("fp-v1");
    assert_eq!(merged.stats.python.mode, ResolutionMode::FullHit);
    assert_eq!(merged.stats.scripts.mode, ResolutionMode::FullHit);
}

#[test]
fn empty_language_subset_preserves_cached_other_languages() {
    let fixture = MultiLangFixture::new("graph-cache-subset");
    let cold = fixture.resolve("fp-v1");
    assert!(cold.stats.saved);

    let rust_only = {
        let _cwd_lock = crate::TEST_CWD_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut subset_cache = open_cache(&fixture);
        subset_cache.resolve_all(
            &[],
            &FxHashMap::default(),
            &[],
            &FxHashMap::default(),
            &fixture.rs_files,
            &fixture.rs_imports,
        )
    };
    assert_eq!(rust_only.stats.rust.mode, ResolutionMode::FullHit);
    assert!(!rust_only.stats.saved);

    let warm = fixture.resolve("fp-v1");
    assert_eq!(warm.stats.python.mode, ResolutionMode::FullHit);
    assert_eq!(warm.stats.scripts.mode, ResolutionMode::FullHit);
    assert_eq!(warm.stats.rust.mode, ResolutionMode::FullHit);
    assert!(!warm.stats.saved);
}
