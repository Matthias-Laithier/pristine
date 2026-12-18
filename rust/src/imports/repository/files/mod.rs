mod listing;

pub use crate::imports::paths::path_suffix;
pub use listing::{CACHE_DIRECTORIES, UNIGNORED_FILES, VENDORED_DIRECTORIES, is_kept, ls_files};

use std::path::Path;

use rustc_hash::FxHashSet;

use self::listing::list_repository_files_using;
use crate::imports::edges::cwd_realpath;
use crate::imports::paths::{dirname, join};
use crate::imports::repository::roots::project_scope_root_str_with;
use crate::imports::repository::session::{ExpandedFiles, GraphSession, ListedFiles, StatMap};

pub fn list_repository_files(root: &Path, current: &str, suffixes: Option<&[&str]>) -> ListedFiles {
    list_repository_files_using(root, current, suffixes, ls_files)
}

pub fn repository_files(root: &Path, current: &str) -> Vec<String> {
    list_repository_files(root, current, None).files
}

fn filtered_listing(all: &ListedFiles, suffixes: &[&str]) -> ListedFiles {
    ListedFiles {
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
    }
}

fn cached_filtered(session: &mut GraphSession, root: &Path, current: &str, suffixes: &[&str]) -> Option<ListedFiles> {
    let filtered = filtered_listing(session.listed_files(root, current)?, suffixes);
    Some(session.cached_files(root, current, Some(suffixes), || filtered))
}

fn repository_listing(
    session: Option<&mut GraphSession>,
    root: &Path,
    current: &str,
    suffixes: Option<&[&str]>,
) -> ListedFiles {
    let Some(session) = session.filter(|session| session.is_active()) else {
        return list_repository_files(root, current, suffixes);
    };
    if let Some(filtered) = suffixes.and_then(|suffixes| cached_filtered(session, root, current, suffixes)) {
        return filtered;
    }
    session.cached_files(root, current, suffixes, || {
        list_repository_files_using(root, current, suffixes, crate::files::git::ls_files)
    })
}

pub fn repository_files_with(session: &mut GraphSession, root: &Path, current: &str) -> Vec<String> {
    repository_listing(Some(session), root, current, None).files
}

fn unique_directories(paths: &[String], current: &str) -> FxHashSet<String> {
    let relative: FxHashSet<String> = paths.iter().map(|path| dirname(path).to_string()).collect();
    let base = current.trim_end_matches('/');
    relative
        .into_iter()
        .map(|directory| {
            if directory.is_empty() {
                current.to_string()
            } else {
                join(base, &directory)
            }
        })
        .collect()
}

fn project_roots(directories: FxHashSet<String>, session: &mut Option<&mut GraphSession>) -> FxHashSet<String> {
    directories
        .into_iter()
        .filter_map(|directory| {
            let caches = session.as_deref_mut().and_then(|session| session.root_caches());
            project_scope_root_str_with(&directory, caches)
        })
        .collect()
}

fn expand_listings(
    roots: FxHashSet<String>,
    session: &mut Option<&mut GraphSession>,
    current: &str,
    suffixes: Option<&[&str]>,
) -> (Vec<String>, StatMap) {
    let mut stats = StatMap::default();
    let mut expanded = Vec::new();
    for root in roots {
        let listed = repository_listing(session.as_deref_mut(), Path::new(&root), current, suffixes);
        expanded.extend(listed.files);
        stats.extend(listed.stats);
    }
    (expanded, stats)
}

fn checked_paths(paths: &[String], suffixes: Option<&[&str]>) -> Vec<String> {
    paths
        .iter()
        .filter(|path| suffixes.is_none_or(|suffixes| suffixes.contains(&path_suffix(path))))
        .cloned()
        .collect()
}

fn expand_uncached(
    mut session: Option<&mut GraphSession>,
    paths: &[String],
    current: &str,
    suffixes: Option<&[&str]>,
) -> ExpandedFiles {
    let directories = unique_directories(paths, current);
    let roots = project_roots(directories, &mut session);
    let (expanded, stats) = expand_listings(roots, &mut session, current, suffixes);
    let mut all: Vec<String> = checked_paths(paths, suffixes).into_iter().chain(expanded).collect();
    all.sort_unstable();
    all.dedup();
    ExpandedFiles { files: all, stats }
}

fn expanded_result(expanded: ExpandedFiles, capture_stats: bool) -> (Vec<String>, StatMap) {
    let ExpandedFiles { files, stats } = expanded;
    (files, if capture_stats { stats } else { StatMap::default() })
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
    expanded_result(expand_uncached(None, paths, current, suffixes), capture_stats)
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
    expanded_result(expanded, capture_stats)
}

pub fn with_repository_files(paths: &[String]) -> Vec<String> {
    expand_repository_files(paths, false, None).0
}
