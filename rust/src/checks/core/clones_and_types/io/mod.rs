use std::fs::File;
use std::io::Read;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use rustc_hash::FxHashMap;

use crate::files::classification::is_generated;
use crate::files::path_roles::{PYTEST_CONFTEST, TEST_FILE_NAME, VENDORED_DIRECTORIES, holds_test_material};
use crate::imports::edges::cwd_realpath;
use crate::imports::repository::files::path_suffix;
use crate::imports::repository::graph::current_session;
use crate::reports::outcomes::Outcome;

pub(crate) use listing::Suffixes;

use listing::{ProbePath, existing, listing_candidates, path_spellings, roots_for};

mod listing;

pub const GENERATED_HEADER_BYTES: usize = 8192;
pub const RUST_SUFFIX: &str = ".rs";
pub const PYTHON_SUFFIX: &str = ".py";
pub const SCRIPT_SUFFIXES: &[&str] = &[".js", ".jsx", ".mjs", ".cjs", ".ts", ".tsx", ".mts", ".cts"];
pub const COMPARED_SUFFIXES: &[&str] = &[".py", ".js", ".jsx", ".mjs", ".cjs", ".ts", ".tsx", ".mts", ".cts"];

const EXEMPT_FOLDER_NAMES: &[&str] = &["alembic", "template", "templates"];

type ExpansionKey = (usize, String, u8, Vec<String>);

static EXPANSION_CACHE: OnceLock<Mutex<FxHashMap<ExpansionKey, Arc<Vec<String>>>>> = OnceLock::new();

pub fn read_text(path: &str) -> Option<String> {
    let bytes = std::fs::read(path).ok()?;
    Some(match String::from_utf8(bytes) {
        Ok(text) => text,
        Err(error) => String::from_utf8_lossy(error.as_bytes()).into_owned(),
    })
}

pub fn has_generated_header(path: &str) -> bool {
    let Ok(metadata) = std::fs::metadata(path) else {
        return false;
    };
    let size = usize::try_from(metadata.len()).unwrap_or(usize::MAX);
    let Ok(mut file) = File::open(path) else {
        return false;
    };
    let mut raw = vec![0u8; GENERATED_HEADER_BYTES];
    let Ok(read) = file.read(&mut raw) else {
        return false;
    };
    raw.truncate(read);
    if read < size && !trim_to_last_line(&mut raw) {
        return false;
    }
    is_generated(&String::from_utf8_lossy(&raw))
}

fn trim_to_last_line(raw: &mut Vec<u8>) -> bool {
    let Some(boundary) = raw.iter().rposition(|byte| *byte == b'\n') else {
        return false;
    };
    raw.truncate(boundary + 1);
    true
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

pub fn expand_clone_files(paths: &[String], outcomes: &FxHashMap<String, Outcome>) -> Arc<Vec<String>> {
    expand(paths, Suffixes::clones(paths), outcomes)
}

pub fn expand_compared_files(paths: &[String], outcomes: &FxHashMap<String, Outcome>) -> Arc<Vec<String>> {
    expand(paths, Suffixes::Compared, outcomes)
}

fn expand(paths: &[String], suffixes: Suffixes, outcomes: &FxHashMap<String, Outcome>) -> Arc<Vec<String>> {
    let Some(session) = current_session() else {
        return Arc::new(expand_uncached(paths, &cwd_realpath(), suffixes, outcomes));
    };
    let current = cwd_realpath();
    let key = (session, current.clone(), suffixes.key(), paths.to_vec());
    let mut cache = lock();
    cache.retain(|(id, _, _, _), _| *id >= session);
    if let Some(cached) = cache.get(&key) {
        return cached.clone();
    }
    let expanded = Arc::new(expand_uncached(paths, &current, suffixes, outcomes));
    cache.insert(key, expanded.clone());
    expanded
}

fn lock() -> MutexGuard<'static, FxHashMap<ExpansionKey, Arc<Vec<String>>>> {
    EXPANSION_CACHE
        .get_or_init(|| Mutex::new(FxHashMap::default()))
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

pub(super) fn expand_uncached(
    paths: &[String],
    current: &str,
    suffixes: Suffixes,
    outcomes: &FxHashMap<String, Outcome>,
) -> Vec<String> {
    if let Some(covered) = covered_by_paths(paths, current, suffixes, outcomes) {
        return covered;
    }
    let (_, inspected) = path_spellings(paths, current);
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

fn covered_by_paths(
    paths: &[String],
    current: &str,
    suffixes: Suffixes,
    outcomes: &FxHashMap<String, Outcome>,
) -> Option<Vec<String>> {
    if paths.is_empty() || !paths.iter().all(|path| outcomes.contains_key(path)) {
        return None;
    }
    let (written, relative) = path_spellings(paths, current);
    let mut all: Vec<String> = paths.iter().filter(|path| suffixes.matches(path)).cloned().collect();
    for name in outcomes.keys() {
        if !suffixes.matches(name) || written.contains(name.as_str()) {
            continue;
        }
        if !relative.contains(name.as_str()) {
            return None;
        }
        all.push(name.clone());
    }
    all.sort_unstable();
    all.dedup();
    Some(all)
}
