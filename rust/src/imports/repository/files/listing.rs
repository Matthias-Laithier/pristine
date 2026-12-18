use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

use rayon::prelude::*;
use rustc_hash::FxHashMap;

use crate::imports::edges::{cwd_realpath, realpath};
use crate::imports::paths::path_suffix;
use crate::imports::repository::session::{ListedFiles, StatMap};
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

type ProbeCandidate = (String, Option<String>);
type ProbeResult = (String, Option<std::fs::Metadata>);
type SharedLsCacheKey = (usize, String, Vec<String>);
type SharedLsCache = FxHashMap<SharedLsCacheKey, Option<Arc<Vec<String>>>>;

fn shared_ls_cache() -> &'static Mutex<SharedLsCache> {
    static CACHE: OnceLock<Mutex<SharedLsCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(FxHashMap::default()))
}

pub fn ls_files(directory: &Path, options: &[&str]) -> Option<Vec<String>> {
    let Some(session_id) = crate::imports::repository::shared::current_session() else {
        return crate::files::git::ls_files_with_paths(directory, options, &[]);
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
        return hit.map(|arc| (*arc).clone());
    }
    let fresh = crate::files::git::ls_files_with_paths(directory, options, &[]).map(Arc::new);
    let mut guard = shared_ls_cache().lock().unwrap_or_else(|error| error.into_inner());
    if guard.len() > 64 {
        guard.clear();
    }
    guard.insert(key, fresh.clone());
    fresh.map(|arc| (*arc).clone())
}

fn probe_candidate((path, probe): ProbeCandidate) -> Option<ProbeResult> {
    let Some(probe) = probe else {
        return Some((path, None));
    };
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

fn rel_path(name: &str, resolved_root: &str, current: &str, prefix: &str) -> String {
    let resolved = format!("{resolved_root}/{name}");
    if resolved == current {
        String::from(".")
    } else {
        resolved.strip_prefix(prefix).unwrap_or(&resolved).to_string()
    }
}

fn is_dir_kept(name: &str, kept_dirs: &mut FxHashMap<String, bool>) -> bool {
    let Some(slash) = name.rfind('/') else {
        return true;
    };
    let directory = &name[..slash];
    if let Some(allowed) = kept_dirs.get(directory) {
        return *allowed;
    }
    let allowed = is_kept(name);
    kept_dirs.insert(directory.to_string(), allowed);
    allowed
}

struct ListContext {
    listed: String,
    resolved_root: String,
    current: String,
    prefix: String,
    same_root: bool,
    use_rel_stat: bool,
    seeds: Option<Arc<SeededImports>>,
}

impl ListContext {
    fn new(root: &Path, current: &str) -> Self {
        let listed = root.to_string_lossy().into_owned();
        let resolved_root = realpath(&listed);
        let same_root = resolved_root == current;
        let use_rel_stat = same_root && listed == current && current == cwd_realpath();
        let prefix = format!("{}/", current.trim_end_matches('/'));
        let seeds = crate::imports::repository::shared::worker_imports(current);
        Self {
            listed,
            resolved_root,
            current: current.to_string(),
            prefix,
            same_root,
            use_rel_stat,
            seeds,
        }
    }

    fn candidate(
        &self,
        name: &str,
        suffixes: Option<&[&str]>,
        kept_dirs: &mut FxHashMap<String, bool>,
    ) -> Option<ProbeCandidate> {
        if suffixes.is_some_and(|suffixes| !suffixes.contains(&path_suffix(name))) || !is_dir_kept(name, kept_dirs) {
            return None;
        }
        let rel = if self.same_root {
            name.to_string()
        } else {
            rel_path(name, &self.resolved_root, &self.current, &self.prefix)
        };
        let seeded = self
            .seeds
            .as_deref()
            .is_some_and(|seeds| seeds.python.contains_key(&rel) || seeds.scripts.contains_key(&rel));
        let probe = if seeded {
            None
        } else if self.use_rel_stat {
            Some(name.to_string())
        } else {
            Some(format!("{}/{name}", self.listed))
        };
        Some((rel, probe))
    }
}

pub(super) fn list_repository_files_using(
    root: &Path,
    current: &str,
    suffixes: Option<&[&str]>,
    list: fn(&Path, &[&str]) -> Option<Vec<String>>,
) -> ListedFiles {
    let mut files = Vec::new();
    let mut stats = StatMap::default();
    let context = ListContext::new(root, current);
    let Some(names) = list(root, UNIGNORED_FILES) else {
        return ListedFiles { files, stats };
    };
    let mut kept_dirs = FxHashMap::default();
    let candidates: Vec<_> = names
        .iter()
        .filter_map(|name| context.candidate(name, suffixes, &mut kept_dirs))
        .collect();
    for (rel, meta) in probe_candidates(candidates).into_iter().flatten() {
        files.push(rel.clone());
        stats.insert(rel, meta);
    }
    ListedFiles { files, stats }
}
