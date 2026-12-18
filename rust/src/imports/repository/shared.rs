use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use rustc_hash::FxHashMap;

use crate::imports::edges::{ImportEdge, SourceFile};
use crate::imports::python_imports::read_all_python_edges;
use crate::imports::python_statements::PythonImport;
use crate::imports::repository::session::ImportGraph;
use crate::imports::rust_imports::RustImport;
use crate::imports::script_imports::edges::read_script_edges;

static SHARED_SESSION_DEPTH: AtomicUsize = AtomicUsize::new(0);
static SHARED_SESSION_ID: AtomicUsize = AtomicUsize::new(0);
static NEXT_SESSION_ID: AtomicUsize = AtomicUsize::new(0);
static SESSION_TRANSITION: Mutex<()> = Mutex::new(());
static SHARED_GRAPHS: OnceLock<Mutex<FxHashMap<GraphKey, SharedGraphCell>>> = OnceLock::new();
static SHARED_WORKER_IMPORTS: OnceLock<Mutex<FxHashMap<SeedKey, Arc<SeededImports>>>> = OnceLock::new();

type GraphKey = (usize, String, Vec<String>);
type SeedKey = (usize, String);
type SharedGraphCell = Arc<OnceLock<Arc<ImportGraph>>>;

#[derive(Debug, Clone, Default)]
pub struct SeededImports {
    pub python: FxHashMap<String, Vec<PythonImport>>,
    pub scripts: FxHashMap<String, Vec<(String, usize)>>,
    pub rust: FxHashMap<String, Vec<RustImport>>,
}

#[derive(Debug)]
pub struct SharedGraphSession {
    _private: (),
}

impl SeededImports {
    fn is_empty(&self) -> bool {
        self.python.is_empty() && self.scripts.is_empty() && self.rust.is_empty()
    }

    pub(crate) fn contains(&self, path: &str) -> bool {
        match path.rsplit_once('.').map(|(_, suffix)| suffix) {
            Some("py") => self.python.contains_key(path),
            Some("rs") => self.rust.contains_key(path),
            _ => self.scripts.contains_key(path),
        }
    }
}

fn shared_graphs() -> MutexGuard<'static, FxHashMap<GraphKey, SharedGraphCell>> {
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

pub(crate) fn current_session() -> Option<usize> {
    let depth = SHARED_SESSION_DEPTH.load(Ordering::Acquire);
    let session = SHARED_SESSION_ID.load(Ordering::Acquire);
    (depth != 0).then_some(session).filter(|session| *session != 0)
}

pub fn shared_graph_session_active() -> bool {
    current_session().is_some()
}

fn transition() -> MutexGuard<'static, ()> {
    SESSION_TRANSITION.lock().unwrap_or_else(PoisonError::into_inner)
}

fn prune_finished(retain_from: usize) {
    shared_graphs().retain(|(session, _, _), _| *session >= retain_from);
    shared_worker_seeds().retain(|(session, _), _| *session >= retain_from);
}

pub fn enter_shared_graph_session() -> SharedGraphSession {
    let _transition = transition();
    if SHARED_SESSION_DEPTH.fetch_add(1, Ordering::AcqRel) == 0 {
        let session = NEXT_SESSION_ID.fetch_add(1, Ordering::AcqRel) + 1;
        prune_finished(session);
        SHARED_SESSION_ID.store(session, Ordering::Release);
    }
    SharedGraphSession { _private: () }
}

impl Drop for SharedGraphSession {
    fn drop(&mut self) {
        let _transition = transition();
        if SHARED_SESSION_DEPTH.fetch_sub(1, Ordering::AcqRel) == 1 {
            SHARED_SESSION_ID.store(0, Ordering::Release);
        }
    }
}

fn seed_imports(
    python: FxHashMap<String, Vec<PythonImport>>,
    scripts: FxHashMap<String, Vec<(String, usize)>>,
    rust: FxHashMap<String, Vec<RustImport>>,
) {
    let Some(session) = current_session() else {
        return;
    };
    let key = (session, crate::imports::edges::cwd_realpath());
    let mut seeds = shared_worker_seeds();
    let seeds = Arc::make_mut(seeds.entry(key).or_default());
    seeds.python.extend(python);
    seeds.scripts.extend(scripts);
    seeds.rust.extend(rust);
}

pub fn seed_worker_imports(
    python: FxHashMap<String, Vec<PythonImport>>,
    scripts: FxHashMap<String, Vec<(String, usize)>>,
) {
    seed_imports(python, scripts, FxHashMap::default());
}

pub fn seed_worker_rust_imports(rust: FxHashMap<String, Vec<RustImport>>) {
    seed_imports(FxHashMap::default(), FxHashMap::default(), rust);
}

pub(crate) fn worker_imports(root: &str) -> Option<Arc<SeededImports>> {
    let seeds = shared_worker_seeds();
    let entry = seeds.get(&(current_session()?, root.to_string()))?;
    (!entry.is_empty()).then(|| Arc::clone(entry))
}

pub(crate) fn all_files_seeded(expanded: &[String], base: Option<&str>) -> bool {
    let root = base.map_or_else(crate::imports::edges::cwd_realpath, str::to_string);
    let Some(seeds) = worker_imports(&root) else {
        return false;
    };
    expanded.iter().all(|path| seeds.contains(path))
}

pub(crate) fn sorted_paths(paths: &[String]) -> Vec<String> {
    let mut sorted = paths.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    sorted
}

fn graph_cell(key: GraphKey) -> SharedGraphCell {
    let mut graphs = shared_graphs();
    Arc::clone(graphs.entry(key).or_default())
}

fn build_in_thread(build: impl FnOnce() -> ImportGraph + Send) -> ImportGraph {
    std::thread::scope(|scope| match scope.spawn(build).join() {
        Ok(graph) => graph,
        Err(payload) => std::panic::resume_unwind(payload),
    })
}

pub(crate) fn shared_graph(key: GraphKey, build: impl FnOnce() -> ImportGraph + Send) -> Arc<ImportGraph> {
    let cell = graph_cell(key);
    Arc::clone(cell.get_or_init(|| Arc::new(build_in_thread(build))))
}

pub(crate) fn into_graph(graph: Arc<ImportGraph>) -> ImportGraph {
    Arc::try_unwrap(graph).unwrap_or_else(|shared| (*shared).clone())
}

pub(crate) fn edge_files<'a>(
    paths: impl Iterator<Item = &'a String>,
    source_map: &FxHashMap<String, SourceFile>,
) -> Vec<SourceFile> {
    paths
        .filter(|path| source_map.contains_key(*path))
        .map(|path| SourceFile::lazy(path.clone()))
        .collect()
}

pub(crate) fn source_map(sources: FxHashMap<String, Option<SourceFile>>) -> FxHashMap<String, SourceFile> {
    sources
        .into_iter()
        .filter_map(|(path, source)| Some((path, source?)))
        .collect()
}

pub(crate) fn read_python(files: &[SourceFile], imports: &FxHashMap<String, Vec<PythonImport>>) -> Vec<ImportEdge> {
    if files.is_empty() {
        return Vec::new();
    }
    read_all_python_edges(files, Some(imports))
}

pub(crate) fn read_scripts(files: &[SourceFile], imports: &FxHashMap<String, Vec<(String, usize)>>) -> Vec<ImportEdge> {
    if files.is_empty() {
        return Vec::new();
    }
    read_script_edges(files, Some(imports))
}
