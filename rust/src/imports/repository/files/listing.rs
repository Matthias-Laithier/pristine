use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

use rayon::prelude::*;
use rustc_hash::FxHashMap;

use super::rel::{RelMode, concat_two};
use crate::imports::edges::{cwd_realpath, realpath};
use crate::imports::paths::path_suffix;
use crate::imports::repository::session::ListedFiles;
use crate::imports::repository::shared::SeededImports;

pub const UNIGNORED_FILES: &[&str] = &["--cached", "--others", "--exclude-standard"];
pub const VENDORED_DIRECTORIES: &[&str] = &[
    "node_modules",
    "bower_components",
    "vendor",
    "third_party",
    ".venv",
    "venv",
    "site-packages",
    ".mistral",
];
pub const CACHE_DIRECTORIES: &[&str] = &["__pycache__"];

const PARALLEL_THRESHOLD: usize = 256;

type ProbeCandidate = (String, String);
type ListFiles = fn(&Path, &[&str]) -> Option<Arc<Vec<String>>>;
type ProbeResult = (String, Option<std::fs::Metadata>);
type SharedLsCacheKey = (usize, String, Vec<String>);
type SharedLsCache = FxHashMap<SharedLsCacheKey, Option<Arc<Vec<String>>>>;

fn shared_ls_cache() -> &'static Mutex<SharedLsCache> {
    static CACHE: OnceLock<Mutex<SharedLsCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(FxHashMap::default()))
}

pub(super) fn ls_files_arc(directory: &Path, options: &[&str]) -> Option<Arc<Vec<String>>> {
    let Some(session_id) = crate::imports::repository::shared::current_session() else {
        return crate::files::git::ls_files_cached_arc(directory, options, &[]);
    };
    let dir_key = realpath(&directory.to_string_lossy());
    let opt_key: Vec<String> = options.iter().map(|option| (*option).to_string()).collect();
    let key = (session_id, dir_key, opt_key);
    let hit = shared_ls_cache()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .get(&key)
        .cloned();
    if let Some(hit) = hit {
        return hit;
    }
    let fresh = crate::files::git::ls_files_cached_arc(directory, options, &[]);
    let mut guard = shared_ls_cache().lock().unwrap_or_else(|error| error.into_inner());
    if guard.len() > 64 {
        guard.clear();
    }
    guard.insert(key, fresh.clone());
    fresh
}

pub fn ls_files(directory: &Path, options: &[&str]) -> Option<Vec<String>> {
    ls_files_arc(directory, options).map(|arc| (*arc).clone())
}

fn probe_candidate((path, probe): ProbeCandidate) -> Option<ProbeResult> {
    let meta = std::fs::symlink_metadata(&probe).ok()?;
    let file_type = meta.file_type();
    if file_type.is_file() {
        return Some((path, Some(meta)));
    }
    (file_type.is_symlink() && Path::new(&probe).is_file()).then_some((path, None))
}

fn probe_candidates(candidates: Vec<ProbeCandidate>) -> Vec<Option<ProbeResult>> {
    if candidates.len() >= PARALLEL_THRESHOLD {
        candidates.into_par_iter().map(probe_candidate).collect()
    } else {
        candidates.into_iter().map(probe_candidate).collect()
    }
}

fn is_ignored_directory(name: &str) -> bool {
    VENDORED_DIRECTORIES.contains(&name) || CACHE_DIRECTORIES.contains(&name)
}

pub fn is_kept(name: &str) -> bool {
    name.rsplit_once('/')
        .is_none_or(|(directory, _)| directory.split('/').all(|component| !is_ignored_directory(component)))
}

fn is_dir_kept<'a>(name: &'a str, kept_dirs: &mut FxHashMap<&'a str, bool>) -> bool {
    let Some(slash) = name.rfind('/') else {
        return true;
    };
    let directory = &name[..slash];
    if let Some(allowed) = kept_dirs.get(directory) {
        return *allowed;
    }
    let allowed = directory.split('/').all(|component| !is_ignored_directory(component));
    kept_dirs.insert(directory, allowed);
    allowed
}

struct ListContext {
    listed_slash: String,
    rel_mode: RelMode,
    use_rel_stat: bool,
    seeds: Option<Arc<SeededImports>>,
}

impl ListContext {
    fn new(root: &Path, current: &str) -> Self {
        let listed = root.to_string_lossy().into_owned();
        let resolved_root = realpath(&listed);
        let use_rel_stat = resolved_root == current && listed == current && current == cwd_realpath();
        let seeds = crate::imports::repository::shared::worker_imports(current);
        Self {
            listed_slash: concat_two(&listed, "/"),
            rel_mode: RelMode::new(&resolved_root, current),
            use_rel_stat,
            seeds,
        }
    }

    fn is_seeded(&self, rel: &str) -> bool {
        self.seeds.as_deref().is_some_and(|seeds| seeds.contains(rel))
    }

    fn probe_path(&self, name: &str) -> String {
        if self.use_rel_stat {
            name.to_string()
        } else {
            concat_two(&self.listed_slash, name)
        }
    }
}

fn record_entry(listed: &mut ListedFiles, rel: String, meta: Option<std::fs::Metadata>, capture_stats: bool) {
    if capture_stats {
        listed.stats.insert(rel.clone(), meta);
    }
    listed.files.push(rel);
}

fn is_candidate<'a>(name: &'a str, suffixes: Option<&[&str]>, kept_dirs: &mut FxHashMap<&'a str, bool>) -> bool {
    suffixes.is_none_or(|allowed| allowed.contains(&path_suffix(name))) && is_dir_kept(name, kept_dirs)
}

fn classify_names(
    names: &[String],
    context: &ListContext,
    suffixes: Option<&[&str]>,
    capture_stats: bool,
    listed: &mut ListedFiles,
) -> Vec<ProbeCandidate> {
    let mut kept_dirs: FxHashMap<&str, bool> = FxHashMap::default();
    let mut to_probe: Vec<ProbeCandidate> = Vec::new();
    for name in names {
        if !is_candidate(name, suffixes, &mut kept_dirs) {
            continue;
        }
        let rel = context.rel_mode.format(name);
        if context.is_seeded(&rel) {
            record_entry(listed, rel, None, capture_stats);
        } else {
            to_probe.push((rel, context.probe_path(name)));
        }
    }
    to_probe
}

pub(super) fn list_repository_files_using(
    root: &Path,
    current: &str,
    suffixes: Option<&[&str]>,
    capture_stats: bool,
    list: ListFiles,
) -> ListedFiles {
    let mut listed = ListedFiles::default();
    let context = ListContext::new(root, current);
    let Some(names) = list(root, UNIGNORED_FILES) else {
        return listed;
    };
    let to_probe = classify_names(&names, &context, suffixes, capture_stats, &mut listed);
    for (rel, meta) in probe_candidates(to_probe).into_iter().flatten() {
        record_entry(&mut listed, rel, meta, capture_stats);
    }
    listed
}
