use std::fs;
use std::path::{Path, PathBuf};

use rayon::prelude::*;

use crate::files::git::GIT_ENTRY;
use crate::files::paths::FileStat;
use crate::files::paths::markers::marker_bit;

use super::context::{FastEntry, WalkContext, is_ignored_dir, join_rel};
use super::ignore::{IgnoreRules, IgnoreStack};

const PARALLEL_DIR_THRESHOLD: usize = 2;

pub(super) struct DirTask {
    pub fs_path: PathBuf,
    pub rel_dir: String,
    pub out_dir: String,
    pub stack: IgnoreStack,
    pub load_local_ignore: bool,
}

fn read_dir_entries(path: &Path, walk: &WalkContext) -> Option<Vec<fs::DirEntry>> {
    fs::read_dir(path)
        .and_then(|iter| iter.collect::<Result<Vec<_>, _>>())
        .map_err(|_| walk.set_abort())
        .ok()
}

fn prepare_local_stack(task: &DirTask, entries: &[fs::DirEntry], walk: &WalkContext) -> Option<IgnoreStack> {
    if !task.rel_dir.is_empty() && entries.iter().any(|entry| entry.file_name() == GIT_ENTRY) {
        walk.set_abort();
        return None;
    }
    if !task.load_local_ignore || !entries.iter().any(|entry| entry.file_name() == ".gitignore") {
        return Some(task.stack.clone());
    }
    match IgnoreRules::from_file(&task.fs_path.join(".gitignore"), &task.rel_dir, walk.ignore_case) {
        Some(Some(rule)) => Some(task.stack.with_rule(rule)),
        Some(None) => Some(task.stack.clone()),
        None => {
            walk.set_abort();
            None
        }
    }
}

fn entry_stat(entry: &fs::DirEntry, want_stats: bool) -> Option<FileStat> {
    want_stats
        .then(|| entry.metadata().ok().map(|meta| FileStat::from_metadata(&meta)))
        .flatten()
}

#[derive(Default)]
struct DirOutput {
    files: Vec<FastEntry>,
    pending: Vec<DirTask>,
    scratch: Vec<usize>,
}

fn classify_file_entry(
    entry: &fs::DirEntry,
    rel_path: &str,
    out_name: String,
    is_symlink: bool,
    stack: &IgnoreStack,
    walk: &WalkContext,
    scratch: &mut Vec<usize>,
) -> Option<FastEntry> {
    if walk.is_case_shadowed(rel_path) {
        return None;
    }
    if !walk.is_tracked(rel_path) && stack.is_file_ignored(rel_path, scratch) {
        return None;
    }
    if is_symlink {
        return entry.path().is_file().then_some(FastEntry {
            name: out_name,
            stat: None,
            is_symlink: true,
        });
    }
    Some(FastEntry {
        name: out_name,
        stat: entry_stat(entry, walk.want_stats),
        is_symlink: false,
    })
}

fn queue_if_walkable(
    entry: &fs::DirEntry,
    name: &str,
    rel_path: String,
    out_name: String,
    stack: &IgnoreStack,
    walk: &WalkContext,
    output: &mut DirOutput,
) {
    if is_ignored_dir(name) || walk.is_gitlink(&rel_path) || stack.is_dir_ignored(&rel_path, &mut output.scratch) {
        return;
    }
    output.pending.push(DirTask {
        fs_path: entry.path(),
        rel_dir: rel_path,
        out_dir: out_name,
        stack: stack.clone(),
        load_local_ignore: true,
    });
}

fn entry_name_and_type(entry: &fs::DirEntry, walk: &WalkContext) -> Option<(String, fs::FileType)> {
    let raw_name = entry.file_name();
    let Some(name) = raw_name.to_str() else {
        walk.set_abort();
        return None;
    };
    if name == GIT_ENTRY {
        return None;
    }
    let Ok(file_type) = entry.file_type() else {
        walk.set_abort();
        return None;
    };
    Some((name.to_string(), file_type))
}

fn process_entry(
    entry: &fs::DirEntry,
    task: &DirTask,
    stack: &IgnoreStack,
    walk: &WalkContext,
    output: &mut DirOutput,
) {
    let Some((name, file_type)) = entry_name_and_type(entry, walk) else {
        return;
    };
    let rel_path = join_rel(&task.rel_dir, &name);
    let out_name = join_rel(&task.out_dir, &name);
    if file_type.is_dir() {
        queue_if_walkable(entry, &name, rel_path, out_name, stack, walk, output);
        return;
    }
    let is_symlink = file_type.is_symlink();
    if (file_type.is_file() || is_symlink)
        && let Some(found) =
            classify_file_entry(entry, &rel_path, out_name, is_symlink, stack, walk, &mut output.scratch)
    {
        output.files.push(found);
    }
}

pub(super) type WalkOutput = (Vec<FastEntry>, Vec<(PathBuf, u32)>);

fn seed_markers(task: &DirTask, entries: &[fs::DirEntry], walk: &WalkContext) -> Vec<(PathBuf, u32)> {
    if !walk.want_stats {
        return Vec::new();
    }
    let mask = entries
        .iter()
        .fold(0u32, |acc, e| acc | e.file_name().to_str().map_or(0, marker_bit));
    vec![(task.fs_path.clone(), mask)]
}

fn walk_children(pending: Vec<DirTask>, walk: &WalkContext) -> Vec<WalkOutput> {
    if pending.len() >= PARALLEL_DIR_THRESHOLD {
        pending.into_par_iter().map(|sub| walk_directory(sub, walk)).collect()
    } else {
        pending.into_iter().map(|sub| walk_directory(sub, walk)).collect()
    }
}

pub(super) fn walk_directory(task: DirTask, walk: &WalkContext) -> WalkOutput {
    if walk.aborted() {
        return WalkOutput::default();
    }
    let Some(entries) = read_dir_entries(&task.fs_path, walk) else {
        return WalkOutput::default();
    };
    let Some(stack) = prepare_local_stack(&task, &entries, walk) else {
        return WalkOutput::default();
    };
    let mut output = DirOutput::default();
    for entry in &entries {
        if walk.aborted() {
            return WalkOutput::default();
        }
        process_entry(entry, &task, &stack, walk, &mut output);
    }
    let mut dir_markers = seed_markers(&task, &entries, walk);
    for (child_files, child_markers) in walk_children(output.pending, walk) {
        output.files.extend(child_files);
        dir_markers.extend(child_markers);
    }
    (output.files, dir_markers)
}
