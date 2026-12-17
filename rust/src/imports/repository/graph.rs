//! Full repository import graph assembly.
//!
//! Entering a [`SharedGraphSession`] around the path-check phase makes every
//! graph built for the same `(working directory, paths)` pair compute once and
//! serve all checks from that build.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use rustc_hash::FxHashMap;

use crate::imports::edges::SourceFile;
use crate::imports::import_cache::ImportCache;
use crate::imports::python_imports::read_all_python_edges;
use crate::imports::python_statements::PythonImport;
use crate::imports::repository::files::{
    expand_repository_files, expand_repository_files_with, expand_repository_files_with_current,
};
use crate::imports::repository::session::{GraphSession, ImportGraph, StatMap};
use crate::imports::repository::sources::{graph_sources, graph_sources_at};
use crate::imports::script_imports::edges::read_script_edges;
use crate::imports::script_imports::targets::SCRIPT_SUFFIXES;

type GraphKey = (usize, String, Vec<String>);
type SeedKey = (usize, String);

/// Python and script imports already extracted by the scan workers. Seeding
/// them lets graph building skip both the file read and the parse. Seeds are
/// tied to a session and to the repository root they were extracted in, so
/// graphs resolved for another working directory never reuse them.
#[derive(Debug, Clone, Default)]
pub struct SeededImports {
    pub python: FxHashMap<String, Vec<PythonImport>>,
    pub scripts: FxHashMap<String, Vec<(String, usize)>>,
}

impl SeededImports {
    fn is_empty(&self) -> bool {
        self.python.is_empty() && self.scripts.is_empty()
    }
}

static SHARED_SESSION_DEPTH: AtomicUsize = AtomicUsize::new(0);
static SHARED_SESSION_ID: AtomicUsize = AtomicUsize::new(0);
static NEXT_SESSION_ID: AtomicUsize = AtomicUsize::new(0);
static SESSION_TRANSITION: Mutex<()> = Mutex::new(());
static SHARED_GRAPHS: OnceLock<Mutex<FxHashMap<GraphKey, Arc<ImportGraph>>>> = OnceLock::new();
static SHARED_WORKER_IMPORTS: OnceLock<Mutex<FxHashMap<SeedKey, Arc<SeededImports>>>> = OnceLock::new();

fn shared_graphs() -> MutexGuard<'static, FxHashMap<GraphKey, Arc<ImportGraph>>> {
    SHARED_GRAPHS
        .get_or_init(|| Mutex::new(FxHashMap::default()))
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

fn shared_worker_seeds() -> MutexGuard<'static, FxHashMap<SeedKey, Arc<SeededImports>>> {
    SHARED_WORKER_IMPORTS
        .get_or_init(|| Mutex::new(FxHashMap::default()))
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

/// Live session id, or `None` outside a shared session. Entries are keyed by
/// this id, so a finished session's cache is never read by a later one.
pub(crate) fn current_session() -> Option<usize> {
    if SHARED_SESSION_DEPTH.load(Ordering::Acquire) == 0 {
        return None;
    }
    match SHARED_SESSION_ID.load(Ordering::Acquire) {
        0 => None,
        session => Some(session),
    }
}

/// Whether a shared graph session is currently alive in the process.
pub fn shared_graph_session_active() -> bool {
    current_session().is_some()
}

pub(crate) fn active_session_id() -> Option<usize> {
    current_session()
}

/// Drop entries from finished sessions. Only the session that observes a zero
/// depth can start pruning, so entries of a live session are never removed.
fn prune_finished_sessions(retain_from: usize) {
    shared_graphs().retain(|(session, _, _), _| *session >= retain_from);
    shared_worker_seeds().retain(|(session, _), _| *session >= retain_from);
}

/// RAII guard for a process-scoped shared graph session. Every graph built
/// while a guard is alive is cached for the whole session, so parallel path
/// checks asking for the same `(current directory, paths)` pair share one
/// build instead of re-reading and re-parsing the repository.
#[derive(Debug)]
pub struct SharedGraphSession {
    _private: (),
}

pub fn enter_shared_graph_session() -> SharedGraphSession {
    let _transition = SESSION_TRANSITION.lock().unwrap_or_else(PoisonError::into_inner);
    if SHARED_SESSION_DEPTH.fetch_add(1, Ordering::AcqRel) == 0 {
        let session = NEXT_SESSION_ID.fetch_add(1, Ordering::AcqRel) + 1;
        prune_finished_sessions(session);
        SHARED_SESSION_ID.store(session, Ordering::Release);
    }
    SharedGraphSession { _private: () }
}

impl Drop for SharedGraphSession {
    fn drop(&mut self) {
        let _transition = SESSION_TRANSITION.lock().unwrap_or_else(PoisonError::into_inner);
        if SHARED_SESSION_DEPTH.fetch_sub(1, Ordering::AcqRel) == 1 {
            SHARED_SESSION_ID.store(0, Ordering::Release);
        }
    }
}

/// Seed imports extracted by the scan workers into the active shared session.
/// Seeds are scoped to the current working directory they were produced in.
pub fn seed_worker_imports(
    python: FxHashMap<String, Vec<PythonImport>>,
    scripts: FxHashMap<String, Vec<(String, usize)>>,
) {
    let Some(session) = current_session() else {
        return;
    };
    let key = (session, crate::imports::edges::cwd_realpath());
    let mut seeds = shared_worker_seeds();
    let seeds = Arc::make_mut(seeds.entry(key).or_default());
    seeds.python.extend(python);
    seeds.scripts.extend(scripts);
}

/// Worker imports for the active session and repository root, or `None` when
/// they were not seeded.
pub(crate) fn shared_worker_imports(session: usize, root: &str) -> Option<Arc<SeededImports>> {
    let seeds = shared_worker_seeds();
    let entry = seeds.get(&(session, root.to_string()))?;
    (!entry.is_empty()).then(|| Arc::clone(entry))
}

fn sorted_paths(paths: &[String]) -> Vec<String> {
    let mut sorted = paths.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    sorted
}

/// One build per key: concurrent callers block on the cache lock and reuse the
/// finished graph instead of recomputing it. The build runs on its own thread
/// so its nested `par_iter` extraction uses the global Rayon pool even when the
/// callers are workers of the `--jobs`-bounded pool; those workers wait for the
/// one shared result instead of duplicating the reads and parses.
fn shared_graph(key: GraphKey, build: impl FnOnce() -> ImportGraph + Send) -> ImportGraph {
    let mut graphs = shared_graphs();
    if let Some(cached) = graphs.get(&key) {
        return (**cached).clone();
    }
    let graph = std::thread::scope(|scope| match scope.spawn(build).join() {
        Ok(graph) => graph,
        Err(payload) => std::panic::resume_unwind(payload),
    });
    graphs.insert(key, Arc::new(graph.clone()));
    graph
}

pub fn graph_suffixes() -> Vec<&'static str> {
    let mut suffixes: Vec<&'static str> = SCRIPT_SUFFIXES.to_vec();
    suffixes.push(".py");
    suffixes
}

fn finish_graph(
    session: Option<&mut GraphSession>,
    cache: Option<&mut ImportCache>,
    expanded: Vec<String>,
    stats: StatMap,
    base: Option<&str>,
) -> ImportGraph {
    let sources = match base {
        Some(base) => graph_sources_at(&expanded, cache, &stats, Some(base)),
        None => graph_sources(&expanded, cache, &stats),
    };
    if let Some(session) = session {
        session.remember_sources(sources.sources.clone());
        session.remember_imports(sources.python.clone(), sources.scripts.clone());
    }
    let source_map: FxHashMap<String, SourceFile> = sources
        .sources
        .iter()
        .filter_map(|(path, source)| source.as_ref().map(|source| (path.clone(), source.clone())))
        .collect();
    let python_files: Vec<SourceFile> = sources
        .python
        .keys()
        .filter_map(|path| source_map.get(path).cloned())
        .collect();
    let script_files: Vec<SourceFile> = sources
        .scripts
        .keys()
        .filter_map(|path| source_map.get(path).cloned())
        .collect();
    let mut edges = Vec::new();
    if !python_files.is_empty() {
        edges.extend(read_all_python_edges(&python_files, Some(&sources.python)));
    }
    if !script_files.is_empty() {
        edges.extend(read_script_edges(&script_files, Some(&sources.scripts)));
    }
    ImportGraph {
        sources: source_map,
        edges,
    }
}

/// Build a graph for an explicit repository root without a session cache.
pub fn build_import_graph_at(paths: &[String], current: &str, cache: Option<&mut ImportCache>) -> ImportGraph {
    let Some(cache) = cache else {
        let Some(session) = current_session() else {
            return build_graph_at(paths, current, None);
        };
        let key = (session, current.to_string(), sorted_paths(paths));
        return shared_graph(key, || build_graph_at(paths, current, None));
    };
    let graph = build_graph_at(paths, current, Some(&mut *cache));
    cache.save();
    graph
}

fn build_graph_at(paths: &[String], current: &str, cache: Option<&mut ImportCache>) -> ImportGraph {
    let suffixes = graph_suffixes();
    let (expanded, stats) = expand_repository_files_with_current(paths, true, Some(&suffixes), current);
    finish_graph(None, cache, expanded, stats, Some(current))
}

pub fn build_import_graph(paths: &[String]) -> ImportGraph {
    let current = crate::imports::edges::cwd_realpath();
    build_import_graph_at(paths, &current, None)
}

/// Build through a session so listings, sources, and the graph itself are
/// cached for the duration of the scan.
pub fn build_import_graph_with_session(session: &mut GraphSession, paths: &[String]) -> ImportGraph {
    let suffixes = graph_suffixes();
    let (expanded, stats) = expand_repository_files_with(session, paths, true, Some(&suffixes));
    let mut cache = ImportCache::open();
    let graph = finish_graph(Some(session), cache.as_mut(), expanded, stats, None);
    if let Some(cache) = cache.as_mut() {
        cache.save();
    }
    graph
}

/// Uncached graph for an explicit set of paths.
pub fn repository_import_graph(paths: &[String]) -> ImportGraph {
    let current = crate::imports::edges::cwd_realpath();
    build_import_graph_at(paths, &current, None)
}

pub fn repository_import_graph_in(session: &mut GraphSession, paths: &[String]) -> ImportGraph {
    if !session.is_active() {
        return repository_import_graph(paths);
    }
    session.cached_graph(paths, |session| build_import_graph_with_session(session, paths))
}

/// Convenience for callers that only need edges.
pub fn repository_import_edges(paths: &[String]) -> Vec<crate::imports::edges::ImportEdge> {
    repository_import_graph(paths).edges
}

/// Full expansion followed by source extraction, without edge resolution.
pub fn repository_import_data(paths: &[String]) -> (Vec<String>, StatMap) {
    let suffixes = graph_suffixes();
    expand_repository_files(paths, false, Some(&suffixes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::imports::edges::ImportEdge;
    use std::path::PathBuf;
    use std::process::Command;

    struct TempRepo(PathBuf);

    impl TempRepo {
        fn new(label: &str) -> Self {
            static COUNTER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            let counter = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let path =
                std::env::temp_dir().join(format!("pristine-graph-{}-{}-{}", std::process::id(), label, counter));
            std::fs::create_dir_all(&path).expect("temp");
            let status = Command::new("git")
                .arg("-C")
                .arg(&path)
                .args(["init", "--quiet"])
                .status()
                .expect("git");
            assert!(status.success());
            Self(path)
        }

        fn path(&self) -> String {
            std::fs::canonicalize(&self.0)
                .unwrap_or_else(|_| self.0.clone())
                .to_string_lossy()
                .into_owned()
        }

        fn write(&self, name: &str, contents: &str) {
            let path = self.0.join(name);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).expect("parents");
            }
            std::fs::write(path, contents).expect("write");
        }
    }

    impl Drop for TempRepo {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn builds_python_and_script_edges() {
        let repo = TempRepo::new("edges");
        repo.write("app/main.py", "import pkg.helper\n");
        repo.write("pkg/__init__.py", "");
        repo.write("pkg/helper.py", "value = 1\n");
        repo.write("src/app.ts", "import './util';\n");
        repo.write("src/util.ts", "export const u = 1;\n");
        let current = repo.path();
        let graph = build_import_graph_at(&[String::from(".")], &current, None);
        let edges: Vec<(&str, &str)> = graph
            .edges
            .iter()
            .map(|edge| (edge.source.as_str(), edge.target.as_str()))
            .collect();
        assert!(edges.contains(&("app/main.py", "pkg/helper.py")));
        assert!(edges.contains(&("src/app.ts", "src/util.ts")));
        assert!(graph.sources.contains_key("app/main.py"));
    }

    #[test]
    fn generated_files_are_excluded_from_sources() {
        let repo = TempRepo::new("generated");
        repo.write("gen.py", "# @generated\nimport os\n");
        repo.write("real.py", "import os\n");
        let current = repo.path();
        let graph = build_import_graph_at(&[String::from(".")], &current, None);
        assert!(!graph.sources.contains_key("gen.py"));
        assert!(graph.sources.contains_key("real.py"));
    }

    #[test]
    fn explicit_paths_are_included_even_when_not_in_git() {
        let repo = TempRepo::new("explicit");
        let current = repo.path();
        let graph = build_import_graph_at(&[String::from("outside.py")], &current, None);
        assert!(graph.sources.is_empty());
        let (files, _) = repository_import_data(&[String::from("outside.py")]);
        assert!(files.contains(&String::from("outside.py")));
    }

    #[test]
    fn graph_suffixes_cover_python_and_scripts() {
        let suffixes = graph_suffixes();
        assert!(suffixes.contains(&".py"));
        for suffix in SCRIPT_SUFFIXES {
            assert!(suffixes.contains(suffix));
        }
    }

    #[test]
    fn compatibility_spelled_dynamic_imports_join_cycles() {
        let repo = TempRepo::new("compatibility-cycle");
        repo.write(
            "orders.py",
            "import importlib\nimport invoices\n\n\ndef load():\n    \u{ff49}mportlib.\u{ff49}mport_module('taxes')\n",
        );
        repo.write("invoices.py", "import orders\n");
        repo.write("taxes.py", "import rates\nimport orders\n");
        repo.write("rates.py", "import taxes\n");
        let current = repo.path();
        let graph = build_import_graph_at(&[String::from(".")], &current, None);
        let dependency = crate::imports::cycles::dependency_graph(&graph.edges);
        let components = crate::imports::cycles::cyclic_components(&dependency);
        assert_eq!(components.len(), 1);
        assert_eq!(components[0].len(), 4);
        assert!(components[0].contains("orders.py"));
        assert!(components[0].contains("rates.py"));
    }

    #[test]
    fn shared_session_runs_one_build_for_concurrent_callers() {
        static BUILDS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let _guard = enter_shared_graph_session();
        let session = current_session().expect("shared session");
        let key = (session, String::from("shared-dedup"), vec![String::from("unique-path")]);
        std::thread::scope(|scope| {
            let handles: Vec<_> = (0..8)
                .map(|_| {
                    let key = key.clone();
                    scope.spawn(move || {
                        shared_graph(key, || {
                            BUILDS.fetch_add(1, Ordering::SeqCst);
                            std::thread::sleep(std::time::Duration::from_millis(25));
                            ImportGraph::default()
                        })
                    })
                })
                .collect();
            for handle in handles {
                handle.join().expect("shared graph thread");
            }
        });
        assert_eq!(BUILDS.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn shared_session_caches_repository_graphs() {
        let repo = TempRepo::new("shared-repo");
        repo.write("orders.py", "import invoices\n");
        repo.write("invoices.py", "import orders\n");
        let current = repo.path();
        let _guard = enter_shared_graph_session();
        let paths = vec![String::from(".")];
        let first = build_import_graph_at(&paths, &current, None);
        assert_eq!(first.edges.len(), 2);
        repo.write("invoices.py", "value = 1\n");
        let second = build_import_graph_at(&paths, &current, None);
        assert_eq!(second.edges, first.edges);
    }

    #[test]
    fn seeded_worker_imports_skip_reads_and_parsing() {
        struct Restore(PathBuf);

        impl Drop for Restore {
            fn drop(&mut self) {
                let _ = std::env::set_current_dir(&self.0);
            }
        }

        let repo = TempRepo::new("seeded");
        repo.write("orders.py", "value = 1\n");
        repo.write("invoices.py", "value = 1\n");
        let current = repo.path();
        let _cwd_lock = crate::TEST_CWD_LOCK.lock().unwrap_or_else(|error| error.into_inner());
        let previous = std::env::current_dir().expect("current directory");
        std::env::set_current_dir(&current).expect("enter repository");
        let _restore = Restore(previous);
        let _guard = enter_shared_graph_session();
        seed_worker_imports(
            FxHashMap::from_iter([
                (String::from("orders.py"), vec![PythonImport::bare(9, 0, "invoices")]),
                (String::from("invoices.py"), vec![PythonImport::bare(3, 0, "orders")]),
            ]),
            FxHashMap::default(),
        );
        let probe = shared_worker_imports(current_session().expect("session"), &current);
        assert!(probe.is_some());
        let graph = build_import_graph_at(&[String::from(".")], &current, None);
        assert_eq!(graph.edges.len(), 2);
        assert!(graph.edges.contains(&ImportEdge::new("orders.py", "invoices.py", 9)));
        assert!(graph.edges.contains(&ImportEdge::new("invoices.py", "orders.py", 3)));
        assert!(!graph.sources["orders.py"].is_loaded());
    }
}
