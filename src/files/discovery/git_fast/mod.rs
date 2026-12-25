mod config;
mod context;
mod ignore;
mod index;
mod pattern;
mod walk;

#[cfg(test)]
mod ignore_tests;
#[cfg(test)]
mod tests;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError};

use rustc_hash::FxHashSet;

use crate::files::git;
#[cfg(test)]
use crate::files::paths::realpath;
use crate::files::paths::{FileStat, has_fresh_stats, record_discovered_dir_markers};

use self::config::{RepoContext, global_ignore_path, resolve_standard_repo};
pub(crate) use self::context::FastEntry;
use self::context::{WalkContext, is_ignored_dir, join_rel};
use self::ignore::{IgnoreRules, IgnoreStack};
use self::index::read_index_entries;
use self::walk::{DirTask, walk_directory};

fn push_ignore_file(stack: &mut IgnoreStack, path: &Path, prefix: &str, ignore_case: bool) -> Option<()> {
    if let Some(rule) = IgnoreRules::from_file(path, prefix, ignore_case)? {
        stack.push(rule);
    }
    Some(())
}

fn build_initial_stack(ctx: &RepoContext, dir_rel: &str) -> Option<(IgnoreStack, bool)> {
    let mut stack = IgnoreStack::default();
    if let Some(global) = global_ignore_path() {
        push_ignore_file(&mut stack, &global, "", ctx.ignore_case)?;
    }
    push_ignore_file(&mut stack, &ctx.git_dir.join("info/exclude"), "", ctx.ignore_case)?;
    push_ignore_file(&mut stack, &ctx.repo_root.join(".gitignore"), "", ctx.ignore_case)?;
    if dir_rel.is_empty() {
        return Some((stack, false));
    }
    let mut current = String::new();
    let mut fs_dir = ctx.repo_root.clone();
    let mut scratch = Vec::new();
    for component in dir_rel.split('/') {
        current = join_rel(&current, component);
        if stack.is_dir_ignored(&current, &mut scratch) {
            return Some((stack, true));
        }
        fs_dir.push(component);
        push_ignore_file(&mut stack, &fs_dir.join(".gitignore"), &current, ctx.ignore_case)?;
    }
    Some((stack, false))
}

fn tracked_out_name<'a>(tracked_path: &'a str, dir_rel: &str) -> Option<&'a str> {
    let out_name = if dir_rel.is_empty() {
        tracked_path
    } else {
        let rest = tracked_path.strip_prefix(dir_rel)?;
        rest.strip_prefix('/')?
    };
    let has_ignored_parent = out_name
        .rsplit_once('/')
        .is_some_and(|(parent, _)| parent.split('/').any(is_ignored_dir));
    (!has_ignored_parent).then_some(out_name)
}

fn stat_tracked(dir_real: &Path, out_name: &str, want_stats: bool) -> Option<FastEntry> {
    let full = dir_real.join(out_name);
    let meta = fs::symlink_metadata(&full).ok()?;
    let file_type = meta.file_type();
    if file_type.is_file() {
        let stat = want_stats.then(|| FileStat::from_metadata(&meta));
        return Some(FastEntry {
            name: out_name.to_string(),
            stat,
            is_symlink: false,
        });
    }
    (file_type.is_symlink() && full.is_file()).then(|| FastEntry {
        name: out_name.to_string(),
        stat: None,
        is_symlink: true,
    })
}

fn append_unvisited_tracked(entries: &mut Vec<FastEntry>, walk: &WalkContext, dir_real: &Path, dir_rel: &str) {
    let visited: FxHashSet<&str> = entries.iter().map(|entry| entry.name.as_str()).collect();
    let mut unvisited = Vec::new();
    for tracked_path in &walk.tracked {
        let Some(out_name) = tracked_out_name(tracked_path, dir_rel) else {
            continue;
        };
        if visited.contains(out_name) {
            continue;
        }
        if let Some(entry) = stat_tracked(dir_real, out_name, walk.want_stats) {
            unvisited.push(entry);
        }
    }
    entries.extend(unvisited);
}

fn directory_rel(dir_real: &Path, repo_root: &Path) -> Option<String> {
    if dir_real == repo_root {
        return Some(String::new());
    }
    Some(dir_real.strip_prefix(repo_root).ok()?.to_str()?.to_string())
}

pub(crate) fn fast_git_files_resolved(dir_real: &Path) -> Option<Vec<FastEntry>> {
    let ctx = resolve_standard_repo(dir_real)?;
    let dir_rel = directory_rel(dir_real, &ctx.repo_root)?;
    let (stack, ancestor_ignored) = build_initial_stack(&ctx, &dir_rel)?;
    let index = read_index_entries(&ctx.git_dir)?;
    let walk = WalkContext::new(index.tracked, index.gitlinks, ctx.ignore_case, has_fresh_stats());
    if walk.is_inside_gitlink(&dir_rel) {
        return None;
    }
    let (mut entries, dir_markers) = if ancestor_ignored {
        (Vec::new(), Vec::new())
    } else {
        let root_task = DirTask {
            fs_path: dir_real.to_path_buf(),
            rel_dir: dir_rel.clone(),
            out_dir: String::new(),
            stack,
            load_local_ignore: false,
        };
        walk_directory(root_task, &walk)
    };
    if walk.aborted() {
        return None;
    }
    if !dir_markers.is_empty() {
        record_discovered_dir_markers(dir_markers);
    }
    append_unvisited_tracked(&mut entries, &walk, dir_real, &dir_rel);
    Some(entries)
}

#[cfg(test)]
pub(crate) fn fast_git_files(directory: &Path) -> Option<Vec<FastEntry>> {
    fast_git_files_resolved(&PathBuf::from(realpath(&directory.to_string_lossy())))
}

fn ls_files_cache_key_resolved(dir_real: &Path) -> (PathBuf, Vec<String>, Vec<String>) {
    (
        dir_real.to_path_buf(),
        git::UNIGNORED_FILES.iter().map(|opt| (*opt).to_string()).collect(),
        Vec::new(),
    )
}

pub(crate) fn cached_ls_files_resolved(dir_real: &Path) -> Option<Option<Arc<Vec<String>>>> {
    let cache = git::current_ls_files_cache()?;
    let guard = cache.lock().unwrap_or_else(PoisonError::into_inner);
    guard.get(&ls_files_cache_key_resolved(dir_real)).cloned()
}

pub(crate) fn store_ls_files_cache_resolved(dir_real: &Path, entries: &[FastEntry]) {
    let Some(cache) = git::current_ls_files_cache() else {
        return;
    };
    let names: Vec<String> = entries.iter().map(|entry| entry.name.clone()).collect();
    cache
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(ls_files_cache_key_resolved(dir_real), Some(Arc::new(names)));
}

#[cfg(test)]
pub(crate) fn store_ls_files_cache(directory: &Path, entries: &[FastEntry]) {
    store_ls_files_cache_resolved(&PathBuf::from(realpath(&directory.to_string_lossy())), entries);
}

pub(crate) fn filter_entries<'a>(entries: &'a [FastEntry], targets: &[String]) -> Vec<&'a FastEntry> {
    if targets.is_empty() {
        return entries.iter().collect();
    }
    entries
        .iter()
        .filter(|entry| {
            targets.iter().any(|target| {
                let target = target.trim_end_matches('/');
                entry.name == target
                    || (entry.name.starts_with(target) && entry.name.as_bytes().get(target.len()) == Some(&b'/'))
            })
        })
        .collect()
}
