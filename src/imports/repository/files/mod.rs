mod listing;
mod rel;

pub use crate::imports::paths::path_suffix;
pub use listing::{CACHE_DIRECTORIES, UNIGNORED_FILES, VENDORED_DIRECTORIES, is_kept, ls_files};

use std::path::Path;

use rayon::prelude::*;
use rustc_hash::FxHashSet;

use self::listing::{list_repository_files_using, ls_files_arc};
use crate::imports::edges::cwd_realpath;
use crate::imports::paths::{dirname, join};
use crate::imports::repository::roots::{RootCaches, project_scope_root_str_with};
use crate::imports::repository::session::{ExpandedFiles, GraphSession, ListedFiles, StatMap};

const PARALLEL_SORT_THRESHOLD: usize = 4096;

pub fn list_repository_files(root: &Path, current: &str, suffixes: Option<&[&str]>) -> ListedFiles {
    list_repository_files_using(root, current, suffixes, true, ls_files_arc)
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
    capture_stats: bool,
) -> ListedFiles {
    let Some(session) = session.filter(|session| session.is_active()) else {
        return list_repository_files_using(root, current, suffixes, capture_stats, ls_files_arc);
    };
    if let Some(filtered) = suffixes.and_then(|suffixes| cached_filtered(session, root, current, suffixes)) {
        return filtered;
    }
    session.cached_files(root, current, suffixes, || {
        list_repository_files_using(root, current, suffixes, true, |dir, opts| {
            crate::files::git::ls_files_cached_arc(dir, opts, &[])
        })
    })
}

pub fn repository_files_with(session: &mut GraphSession, root: &Path, current: &str) -> Vec<String> {
    repository_listing(Some(session), root, current, None, true).files
}

fn unique_directories(paths: &[String], current: &str) -> FxHashSet<String> {
    let relative: FxHashSet<&str> = paths.iter().map(|path| dirname(path)).collect();
    let base = current.trim_end_matches('/');
    relative
        .into_iter()
        .map(|directory| {
            if directory.is_empty() {
                current.to_string()
            } else {
                join(base, directory)
            }
        })
        .collect()
}

fn project_roots(directories: FxHashSet<String>, session: &mut Option<&mut GraphSession>) -> FxHashSet<String> {
    let mut local = RootCaches::default();
    directories
        .into_iter()
        .filter_map(|directory| {
            let caches = session
                .as_deref_mut()
                .and_then(GraphSession::root_caches)
                .unwrap_or(&mut local);
            project_scope_root_str_with(&directory, Some(caches))
        })
        .collect()
}

fn expand_listings(
    roots: FxHashSet<String>,
    session: &mut Option<&mut GraphSession>,
    current: &str,
    suffixes: Option<&[&str]>,
    capture_stats: bool,
) -> (Vec<String>, StatMap) {
    let mut stats = StatMap::default();
    let mut expanded = Vec::new();
    for root in roots {
        let listed = repository_listing(
            session.as_deref_mut(),
            Path::new(&root),
            current,
            suffixes,
            capture_stats,
        );
        expanded.extend(listed.files);
        stats.extend(listed.stats);
    }
    (expanded, stats)
}

fn append_checked_paths(
    all: &mut Vec<String>,
    paths: &[String],
    suffixes: Option<&[&str]>,
    stats: &StatMap,
    has_stats: bool,
) {
    let extra = paths.iter().filter(|path| {
        suffixes.is_none_or(|s| s.contains(&path_suffix(path))) && (!has_stats || !stats.contains_key(*path))
    });
    all.extend(extra.cloned());
}

fn expand_uncached(
    mut session: Option<&mut GraphSession>,
    paths: &[String],
    current: &str,
    suffixes: Option<&[&str]>,
    capture_stats: bool,
) -> ExpandedFiles {
    let roots = project_roots(unique_directories(paths, current), &mut session);
    let has_stats = capture_stats || session.as_deref().is_some_and(GraphSession::is_active);
    let (mut all, stats) = expand_listings(roots, &mut session, current, suffixes, has_stats);
    append_checked_paths(&mut all, paths, suffixes, &stats, has_stats);
    if all.len() >= PARALLEL_SORT_THRESHOLD {
        all.par_sort_unstable();
    } else {
        all.sort_unstable();
    }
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
    expanded_result(
        expand_uncached(None, paths, current, suffixes, capture_stats),
        capture_stats,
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
        expand_uncached(Some(session), paths, current.as_str(), suffixes, capture_stats)
    });
    expanded_result(expanded, capture_stats)
}

pub fn with_repository_files(paths: &[String]) -> Vec<String> {
    expand_repository_files(paths, false, None).0
}
