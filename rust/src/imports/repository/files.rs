//! Repository file listing and expansion.
//!
//! Listing uses `git ls-files --cached --others --exclude-standard`, matching
//! the Python implementation, with a filesystem probe for regular files.

use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

use rustc_hash::{FxHashMap, FxHashSet};

use crate::imports::edges::{cwd_realpath, realpath};
use crate::imports::paths::path_suffix as suffix_of;
use crate::imports::repository::roots::project_scope_root_str_with;
use crate::imports::repository::session::{ExpandedFiles, GraphSession, ListedFiles, StatMap};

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

fn is_ignored_directory(name: &str) -> bool {
    VENDORED_DIRECTORIES.contains(&name) || CACHE_DIRECTORIES.contains(&name)
}

pub fn is_kept(name: &str) -> bool {
    if !name.contains('/') {
        return true;
    }
    let components: Vec<&str> = name.split('/').collect();
    components[..components.len() - 1]
        .iter()
        .all(|component| !is_ignored_directory(component))
}

pub fn path_suffix(path: &str) -> &str {
    suffix_of(path)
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
    let allowed = directory.split('/').all(|component| !is_ignored_directory(component));
    kept_dirs.insert(directory.to_string(), allowed);
    allowed
}

fn probe_file(probe: &str) -> (bool, Option<std::fs::Metadata>) {
    let Ok(meta) = std::fs::symlink_metadata(probe) else {
        return (false, None);
    };
    let file_type = meta.file_type();
    if file_type.is_file() {
        return (true, Some(meta));
    }
    if file_type.is_symlink() && Path::new(probe).is_file() {
        return (true, None);
    }
    (false, None)
}

type SharedLsCacheKey = (usize, String, Vec<String>);

fn shared_ls_cache() -> &'static Mutex<FxHashMap<SharedLsCacheKey, Option<Arc<Vec<String>>>>> {
    static CACHE: OnceLock<Mutex<FxHashMap<SharedLsCacheKey, Option<Arc<Vec<String>>>>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(FxHashMap::default()))
}

/// Fast pure-Rust `git ls-files` (with git fallback), deduplicated across threads inside an active `SharedGraphSession`.
pub fn ls_files(directory: &Path, options: &[&str]) -> Option<Vec<String>> {
    if let Some(session_id) = crate::imports::repository::graph::active_session_id() {
        let dir_key = realpath(&directory.to_string_lossy());
        let opt_key: Vec<String> = options.iter().map(|s| (*s).to_string()).collect();
        let key = (session_id, dir_key, opt_key);
        if let Some(hit) = shared_ls_cache()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&key)
            .cloned()
        {
            return hit.map(|arc| (*arc).clone());
        }
        let fresh = crate::files::git::ls_files_with_paths(directory, options, &[]).map(Arc::new);
        let mut guard = shared_ls_cache().lock().unwrap_or_else(|e| e.into_inner());
        if guard.len() > 64 {
            guard.clear();
        }
        guard.insert(key, fresh.clone());
        return fresh.map(|arc| (*arc).clone());
    }
    crate::files::git::ls_files_with_paths(directory, options, &[])
}

pub fn list_repository_files(root: &Path, current: &str, suffixes: Option<&[&str]>) -> ListedFiles {
    let listed = root.to_string_lossy().into_owned();
    let resolved_root = realpath(&listed);
    let same_root = resolved_root == current;
    let use_rel_stat = same_root && listed == current && current == cwd_realpath();
    let prefix = format!("{}/", current.trim_end_matches('/'));
    let mut kept_dirs: FxHashMap<String, bool> = FxHashMap::default();
    let mut files = Vec::new();
    let mut stats = StatMap::default();
    let Some(names) = ls_files(root, UNIGNORED_FILES) else {
        return ListedFiles { files, stats };
    };
    for name in names {
        if suffixes.is_some_and(|suffixes| !suffixes.contains(&path_suffix(&name)))
            || !is_dir_kept(&name, &mut kept_dirs)
        {
            continue;
        }
        let rel = if same_root {
            name.clone()
        } else {
            rel_path(&name, &resolved_root, current, &prefix)
        };
        let probe = if use_rel_stat {
            name.clone()
        } else {
            format!("{listed}/{name}")
        };
        let (ok, meta) = probe_file(&probe);
        if !ok {
            continue;
        }
        files.push(rel.clone());
        stats.insert(rel, meta);
    }
    ListedFiles { files, stats }
}

fn repository_listing(
    session: Option<&mut GraphSession>,
    root: &Path,
    current: &str,
    suffixes: Option<&[&str]>,
) -> ListedFiles {
    let Some(session) = session else {
        return list_repository_files(root, current, suffixes);
    };
    if !session.is_active() {
        return list_repository_files(root, current, suffixes);
    }
    if let Some(suffixes) = suffixes {
        if let Some(all) = session.listed_files(root, current) {
            let filtered: ListedFiles = ListedFiles {
                files: all
                    .files
                    .iter()
                    .filter(|path| suffixes.contains(&path_suffix(path)))
                    .cloned()
                    .collect(),
                stats: all
                    .stats
                    .iter()
                    .filter(|(path, _)| suffixes.contains(&path_suffix(path)))
                    .map(|(path, meta)| (path.clone(), meta.clone()))
                    .collect(),
            };
            return session.cached_files(root, current, Some(suffixes), || filtered);
        }
    }
    session.cached_files(root, current, suffixes, || {
        list_repository_files(root, current, suffixes)
    })
}

pub fn repository_files(root: &Path, current: &str) -> Vec<String> {
    list_repository_files(root, current, None).files
}

pub fn repository_files_with(session: &mut GraphSession, root: &Path, current: &str) -> Vec<String> {
    repository_listing(Some(session), root, current, None).files
}

fn unique_directories(paths: &[String], current: &str) -> FxHashSet<String> {
    let mut relative: FxHashSet<String> = FxHashSet::default();
    for path in paths {
        match path.rfind('/') {
            Some(0) => {
                relative.insert(String::from("/"));
            }
            Some(slash) => {
                relative.insert(path[..slash].to_string());
            }
            None => {
                relative.insert(String::new());
            }
        }
    }
    let base = current.trim_end_matches('/');
    relative
        .into_iter()
        .map(|directory| {
            if directory.is_empty() {
                current.to_string()
            } else if directory.starts_with('/') {
                directory
            } else {
                format!("{base}/{directory}")
            }
        })
        .collect()
}

fn expand_uncached(
    session: Option<&mut GraphSession>,
    paths: &[String],
    current: &str,
    suffixes: Option<&[&str]>,
) -> ExpandedFiles {
    let mut session = session;
    let directories = unique_directories(paths, current);
    let mut roots: FxHashSet<String> = FxHashSet::default();
    for directory in directories {
        let caches = session.as_deref_mut().and_then(|session| session.root_caches());
        if let Some(root) = project_scope_root_str_with(&directory, caches) {
            roots.insert(root);
        }
    }
    let mut stats = StatMap::default();
    let mut expanded: Vec<String> = Vec::new();
    for root in roots {
        let listed = repository_listing(session.as_deref_mut(), Path::new(&root), current, suffixes);
        expanded.extend(listed.files);
        if stats.is_empty() {
            stats = listed.stats;
        } else {
            stats.extend(listed.stats);
        }
    }
    let checked: Vec<String> = match suffixes {
        None => paths.to_vec(),
        Some(suffixes) => paths
            .iter()
            .filter(|path| suffixes.contains(&path_suffix(path)))
            .cloned()
            .collect(),
    };
    let mut all: Vec<String> = checked.into_iter().chain(expanded).collect();
    all.sort_unstable();
    all.dedup();
    ExpandedFiles { files: all, stats }
}

pub fn expand_repository_files(
    paths: &[String],
    capture_stats: bool,
    suffixes: Option<&[&str]>,
) -> (Vec<String>, StatMap) {
    expand_repository_files_with_current(paths, capture_stats, suffixes, &cwd_realpath())
}

pub fn expand_repository_files_with_current(
    paths: &[String],
    capture_stats: bool,
    suffixes: Option<&[&str]>,
    current: &str,
) -> (Vec<String>, StatMap) {
    let expanded = expand_uncached(None, paths, current, suffixes);
    (
        expanded.files,
        if capture_stats {
            expanded.stats
        } else {
            StatMap::default()
        },
    )
}

pub fn expand_repository_files_with(
    session: &mut GraphSession,
    paths: &[String],
    capture_stats: bool,
    suffixes: Option<&[&str]>,
) -> (Vec<String>, StatMap) {
    let current = cwd_realpath();
    let expanded = session.cached_expanded(&current, paths, suffixes, |session| {
        expand_uncached(Some(session), paths, current.as_str(), suffixes)
    });
    (
        expanded.files,
        if capture_stats {
            expanded.stats
        } else {
            StatMap::default()
        },
    )
}

pub fn with_repository_files(paths: &[String]) -> Vec<String> {
    expand_repository_files(paths, false, None).0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::process::Command;

    struct TempRepo(PathBuf);

    impl TempRepo {
        fn new(label: &str) -> Self {
            static COUNTER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            let counter = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let path =
                std::env::temp_dir().join(format!("pristine-files-{}-{}-{}", std::process::id(), label, counter));
            std::fs::create_dir_all(&path).expect("temp repo");
            let status = Command::new("git")
                .arg("-C")
                .arg(&path)
                .args(["init", "--quiet"])
                .status()
                .expect("git init");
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
    fn ignored_directories_are_filtered() {
        assert!(is_kept("src/app.py"));
        assert!(!is_kept("node_modules/pkg/file.js"));
        assert!(!is_kept("src/node_modules/file.js"));
        assert!(!is_kept("__pycache__/x.pyc"));
        assert!(!is_kept("vendor/company.py"));
    }

    #[test]
    fn lists_git_repository_files() {
        let repo = TempRepo::new("listing");
        repo.write("a.py", "");
        repo.write("src/b.py", "");
        repo.write("node_modules/c.js", "");
        let current = repo.path();
        let files = repository_files(&repo.0, &current);
        assert_eq!(files, vec!["a.py", "src/b.py"]);
    }

    #[test]
    fn session_caches_repository_listing() {
        let repo = TempRepo::new("cache");
        repo.write("a.py", "");
        let current = repo.path();
        let mut session = GraphSession::new();
        session.enter();
        assert_eq!(repository_files_with(&mut session, &repo.0, &current), vec!["a.py"]);
        repo.write("b.py", "");
        assert_eq!(repository_files_with(&mut session, &repo.0, &current), vec!["a.py"]);
        session.exit();
        assert_eq!(repository_files(&repo.0, &current), vec!["a.py", "b.py"]);
    }

    #[test]
    fn suffix_filters_listing() {
        let repo = TempRepo::new("suffix");
        repo.write("a.py", "");
        repo.write("b.ts", "");
        let current = repo.path();
        let listed = list_repository_files(&repo.0, &current, Some(&[".py"]));
        assert_eq!(listed.files, vec!["a.py"]);
        assert_eq!(path_suffix("src/a.py"), ".py");
        assert_eq!(path_suffix("src/a"), "");
    }

    #[test]
    fn expansion_includes_explicit_paths_and_sorted_repository_files() {
        let repo = TempRepo::new("expand");
        repo.write("a.py", "");
        repo.write("b.py", "");
        let current = repo.path();
        let paths = vec![String::from("outside.py")];
        let (files, _) = expand_repository_files_with_current(&paths, false, None, &current);
        assert_eq!(files, vec!["a.py", "b.py", "outside.py"]);
    }

    #[test]
    fn stats_are_only_returned_on_request() {
        let repo = TempRepo::new("stats");
        repo.write("a.py", "value = 1\n");
        let current = repo.path();
        let paths = vec![String::from("a.py")];
        let (_, stats) = expand_repository_files_with_current(&paths, true, None, &current);
        assert!(!stats.is_empty());
        let (_, empty) = expand_repository_files_with_current(&paths, false, None, &current);
        assert!(empty.is_empty());
    }
}
