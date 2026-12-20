use std::path::Path;

use rustc_hash::FxHashMap;

use super::{TempDir, rust_import};
use crate::imports::import_cache::ImportCache;
use crate::imports::python_statements::PythonImport;
use crate::imports::repository::files::{list_repository_files, repository_files, repository_files_with};
use crate::imports::repository::roots::{normalize_dir, repository_root_with};
use crate::imports::repository::session::{GraphSession, StatMap, is_generated};
use crate::imports::repository::sources::graph_sources;

fn write(dir: &TempDir, name: &str, contents: &str) -> String {
    dir.write(name, contents);
    dir.0.join(name).to_string_lossy().into_owned()
}
#[test]
fn file_listing_session_and_roots() {
    let repo = TempDir::new_repo("listing");
    repo.write("a.py", "value = 1\n");
    repo.write("b.ts", "");
    repo.write("src/b.py", "");
    repo.write("node_modules/c.js", "");
    let current = repo.path();
    assert_eq!(
        list_repository_files(&repo.0, &current, Some(&[".py"])).files,
        vec!["a.py", "src/b.py"]
    );
    assert_eq!(repository_files(&repo.0, &current), vec!["a.py", "b.ts", "src/b.py"]);
    let mut session = GraphSession::new();
    session.enter();
    assert_eq!(
        repository_files_with(&mut session, &repo.0, &current),
        vec!["a.py", "b.ts", "src/b.py"]
    );
    repo.write("later.py", "");
    assert_eq!(
        repository_files_with(&mut session, &repo.0, &current),
        vec!["a.py", "b.ts", "src/b.py"]
    );
    session.exit();
    assert_eq!(
        repository_files(&repo.0, &current),
        vec!["a.py", "b.ts", "later.py", "src/b.py"]
    );
}

#[test]
fn repository_root_and_normalization() {
    let repo = TempDir::new_repo("roots");
    assert_eq!(normalize_dir("a/./b"), "a/b");
    let nested = format!("{}/src", repo.path());
    assert_eq!(
        repository_root_with(Path::new(&nested), None).map(|path| path.to_string_lossy().into_owned()),
        Some(repo.path())
    );
}

#[test]
fn session_caches_imports() {
    let mut session = GraphSession::new();
    session.enter();
    session.remember_imports(
        FxHashMap::from_iter([("a.py".to_string(), vec![PythonImport::bare(1, 0, "b")])]),
        FxHashMap::default(),
    );
    session.remember_rust_imports(FxHashMap::from_iter([(
        "a.rs".to_string(),
        vec![rust_import(1, "b", true, false)],
    )]));
    assert_eq!(session.cached_python_imports("a.py").map(Vec::len), Some(1));
    assert_eq!(session.cached_rust_imports("a.rs").map(Vec::len), Some(1));
    session.exit();
    assert!(session.cached_python_imports("a.py").is_none() && session.cached_rust_imports("a.rs").is_none());
}

#[test]
fn generated_sources_are_skipped() {
    assert!(is_generated("// @generated\nvalue\n"));
    assert!(!is_generated("\"@generated\" in a string\n"));
    let dir = TempDir::new("sources");
    let python = write(&dir, "a.py", "import os\n");
    let script = write(&dir, "b.ts", "import c from './c';\n");
    let rust = write(&dir, "c.rs", "mod d;\n");
    let generated = write(&dir, "gen.py", "# @generated\nimport os\n");
    let sources = graph_sources(
        &[python.clone(), script.clone(), rust.clone(), generated.clone()],
        None,
        &StatMap::default(),
    );
    assert_eq!(sources.python[&python][0].module, "os");
    assert_eq!(sources.scripts[&script][0].0, "./c");
    assert!(sources.rust[&rust][0].is_mod_decl && sources.sources[&generated].is_none());
}

#[test]
fn cache_hits_avoid_source_reads() {
    let dir = TempDir::new("cache");
    let path = write(&dir, "a.py", "import os\n");
    let meta = std::fs::symlink_metadata(&path).expect("meta");
    let stats = StatMap::from_iter([(path.clone(), Some(meta))]);
    let cache_path = dir.0.join("cache.bin");
    let mut cache = ImportCache::open_in(cache_path.clone(), b"secret".to_vec()).expect("cache");
    let sources = graph_sources(std::slice::from_ref(&path), Some(&mut cache), &stats);
    assert!(sources.python[&path][0].module == "os");
    assert_eq!(cache.recorded_len(), 1);
    cache.save();
    let mut cache = ImportCache::open_in(cache_path, b"secret".to_vec()).expect("cache");
    cache.cutoff_ns = i128::MAX;
    let sources = graph_sources(std::slice::from_ref(&path), Some(&mut cache), &stats);
    assert!(!sources.sources[&path].as_ref().expect("source").is_loaded());
}
