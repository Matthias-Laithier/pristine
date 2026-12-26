use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use rustc_hash::FxHashMap;

use crate::files::path_roles::{PYTEST_CONFTEST, TEST_FILE_NAME, VENDORED_DIRECTORIES, holds_test_material};
use crate::imports::edges::cwd_realpath;
use crate::imports::repository::files::path_suffix;
use crate::imports::repository::graph::current_session;

pub(crate) use listing::Suffixes;
pub use source::RUST_SUFFIX;

use listing::{ProbePath, existing, listing_candidates, path_spellings, roots_for};

mod listing;
pub(crate) mod source;

pub const PYTHON_SUFFIX: &str = ".py";
pub const SCRIPT_SUFFIXES: &[&str] = &[".js", ".jsx", ".mjs", ".cjs", ".ts", ".tsx", ".mts", ".cts"];
pub const COMPARED_SUFFIXES: &[&str] = &[".py", ".js", ".jsx", ".mjs", ".cjs", ".ts", ".tsx", ".mts", ".cts"];

const EXEMPT_FOLDER_NAMES: &[&str] = &["alembic", "template", "templates"];

type ExpansionKey = (usize, String, u8, [u8; 32]);
type ExpansionCell = Arc<OnceLock<Arc<Vec<String>>>>;

static EXPANSION_CACHE: OnceLock<Mutex<FxHashMap<ExpansionKey, ExpansionCell>>> = OnceLock::new();

enum Lookup {
    Entry(ExpansionCell),
    DeriveFromRust(ExpansionCell),
}

pub fn compared(path: &str) -> bool {
    let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
    compares_directory(folder) && name != PYTEST_CONFTEST && !TEST_FILE_NAME.is_match(name)
}

pub fn is_compared_python(path: &str) -> bool {
    path_suffix(path) == PYTHON_SUFFIX && compared(path)
}

pub fn is_compared_script(path: &str) -> bool {
    SCRIPT_SUFFIXES.contains(&path_suffix(path)) && compared(path)
}

pub fn is_compared_rust(path: &str) -> bool {
    path_suffix(path) == RUST_SUFFIX && compared(path)
}

fn exempt_folder(name: &str) -> bool {
    let lowered = name.to_lowercase();
    EXEMPT_FOLDER_NAMES.contains(&lowered.as_str()) || lowered.contains("migration") || lowered.ends_with("generated")
}

fn compares_directory(directory: &str) -> bool {
    !directory
        .split('/')
        .any(|part| VENDORED_DIRECTORIES.contains(&part) || holds_test_material(part))
        && !directory.split('/').any(exempt_folder)
}

pub fn expand_clone_files(paths: &[String]) -> Arc<Vec<String>> {
    expand(paths, Suffixes::clones(paths))
}

pub fn expand_compared_files(paths: &[String]) -> Arc<Vec<String>> {
    expand(paths, Suffixes::Compared)
}

fn paths_digest(paths: &[String]) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new();
    hasher.update(&(paths.len() as u64).to_le_bytes());
    for path in paths {
        hasher.update(&(path.len() as u64).to_le_bytes());
        hasher.update(path.as_bytes());
    }
    *hasher.finalize().as_bytes()
}

fn without_rust(paths: &[String]) -> Arc<Vec<String>> {
    Arc::new(
        paths
            .iter()
            .filter(|path| path_suffix(path) != RUST_SUFFIX)
            .cloned()
            .collect(),
    )
}

fn lookup_or_insert(key: &ExpansionKey, suffixes: Suffixes) -> Lookup {
    let mut cache = lock();
    cache.retain(|(id, _, _, _), _| *id >= key.0);
    if let Some(cell) = cache.get(key) {
        return Lookup::Entry(cell.clone());
    }
    if suffixes.key() == 0 {
        let rust_key = (key.0, key.1.clone(), Suffixes::Clones { rust: true }.key(), key.3);
        if let Some(rust_cell) = cache.get(&rust_key) {
            return Lookup::DeriveFromRust(rust_cell.clone());
        }
    }
    let cell = Arc::new(OnceLock::new());
    cache.insert(key.clone(), cell.clone());
    Lookup::Entry(cell)
}

fn expand(paths: &[String], suffixes: Suffixes) -> Arc<Vec<String>> {
    let Some(session) = current_session() else {
        return Arc::new(expand_uncached(paths, &cwd_realpath(), suffixes));
    };
    let current = cwd_realpath();
    let key = (session, current.clone(), suffixes.key(), paths_digest(paths));
    match lookup_or_insert(&key, suffixes) {
        Lookup::Entry(cell) => cell
            .get_or_init(|| Arc::new(expand_uncached(paths, &current, suffixes)))
            .clone(),
        Lookup::DeriveFromRust(rust_cell) => derive_from_rust(session, key, rust_cell, paths, &current),
    }
}

fn derive_from_rust(
    session: usize,
    key: ExpansionKey,
    rust_cell: ExpansionCell,
    paths: &[String],
    current: &str,
) -> Arc<Vec<String>> {
    let full = rust_cell.get_or_init(|| Arc::new(expand_uncached(paths, current, Suffixes::Clones { rust: true })));
    let filtered = without_rust(full);
    let mut cache = lock();
    if current_session() != Some(session) {
        return filtered;
    }
    let cell = cache.entry(key).or_insert_with(|| Arc::new(OnceLock::new()));
    cell.get_or_init(|| filtered).clone()
}

fn lock() -> MutexGuard<'static, FxHashMap<ExpansionKey, ExpansionCell>> {
    EXPANSION_CACHE
        .get_or_init(|| Mutex::new(FxHashMap::default()))
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

pub(super) fn expand_uncached(paths: &[String], current: &str, suffixes: Suffixes) -> Vec<String> {
    let inspected = path_spellings(paths, current);
    let candidates: Vec<ProbePath> = roots_for(paths, current)
        .iter()
        .flat_map(|root| listing_candidates(root, current, suffixes))
        .collect();
    let listed = existing(candidates, &inspected);
    let mut all: Vec<String> = paths
        .iter()
        .filter(|path| suffixes.matches(path))
        .cloned()
        .chain(listed)
        .collect();
    all.sort_unstable();
    all.dedup();
    all
}
