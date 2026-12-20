use std::path::{Path, PathBuf};

use super::{MANIFEST_NAMES, ManifestEntry, PathMap, PathSet, Sources, collect_ancestors, relative_to, walk_ancestors};
use crate::files::git::ls_files_cached_arc;
use crate::files::{IGNORED_DIRECTORY_NAMES, UNIGNORED_FILES};
use crate::imports::paths::basename;
use crate::imports::repository::roots::{RootCaches, project_scope_root_str_with, repository_root_with};

struct GitContext<'a> {
    current: &'a str,
    listed: String,
    resolved_root: String,
    use_relative: bool,
}

impl<'a> GitContext<'a> {
    fn new(repo_root: &Path, current: &'a str) -> Self {
        let listed = repo_root.to_string_lossy().into_owned();
        let resolved_root = std::fs::canonicalize(repo_root)
            .unwrap_or_else(|_| repo_root.to_path_buf())
            .to_string_lossy()
            .into_owned();
        let same_root = resolved_root == current;
        Self {
            current,
            use_relative: same_root && listed == current,
            listed,
            resolved_root,
        }
    }

    fn paths(&self, raw: &str) -> (String, String) {
        let probe = if self.use_relative {
            raw.to_string()
        } else {
            format!("{}/{raw}", self.listed)
        };
        let manifest = if self.resolved_root == self.current {
            raw.to_string()
        } else {
            relative_to(&format!("{}/{raw}", self.resolved_root), self.current)
        };
        (probe, manifest)
    }
}

fn entry_for_directory(
    manifest: &str,
    directory: &str,
    name: &str,
    current_path: &Path,
    relative_dirs: &PathSet,
    above: &PathMap,
) -> Option<ManifestEntry> {
    let (path, relative_dir) = match (relative_dirs.contains(directory), directory.starts_with('/')) {
        (true, _) => (current_path.join(manifest), directory.to_string()),
        (false, true) => (PathBuf::from(manifest), above.get(Path::new(directory))?.clone()),
        _ => return None,
    };
    Some(ManifestEntry {
        path,
        name: name.to_string(),
        relative_dir,
    })
}

fn manifest_entry(
    raw: &str,
    context: &GitContext,
    current_path: &Path,
    relative_dirs: &PathSet,
    above: &PathMap,
) -> Option<ManifestEntry> {
    let name = basename(raw);
    if !MANIFEST_NAMES.contains(&name) {
        return None;
    }
    let ignored = raw
        .rsplit_once('/')
        .is_some_and(|(parent, _)| parent.split('/').any(|part| IGNORED_DIRECTORY_NAMES.contains(part)));
    if ignored {
        return None;
    }
    let (probe, manifest) = context.paths(raw);
    let directory = manifest
        .rfind('/')
        .map_or("", |index| if index == 0 { "/" } else { &manifest[..index] });
    let entry = entry_for_directory(&manifest, directory, name, current_path, relative_dirs, above)?;
    Path::new(&probe).is_file().then_some(entry)
}

fn git_manifest_entries(
    repo_root: &Path,
    current: &str,
    current_path: &Path,
    relative_dirs: &PathSet,
    above: &PathMap,
) -> Option<Vec<ManifestEntry>> {
    let raw_files = ls_files_cached_arc(repo_root, &UNIGNORED_FILES, &[])?;
    if raw_files.is_empty() {
        return None;
    }
    let context = GitContext::new(repo_root, current);
    Some(
        raw_files
            .iter()
            .filter_map(|raw| manifest_entry(raw, &context, current_path, relative_dirs, above))
            .collect(),
    )
}

fn scope_root(directory: &Path, caches: &mut RootCaches) -> Option<PathBuf> {
    let text = directory.to_string_lossy();
    project_scope_root_str_with(text.as_ref(), Some(caches))
        .map(PathBuf::from)
        .or_else(|| repository_root_with(directory, Some(caches)))
        .and_then(|path| std::fs::canonicalize(path).ok())
}

fn walk_external(
    external_dirs: &PathSet,
    current_path: &Path,
    current: &str,
    caches: &mut RootCaches,
    above: &mut PathMap,
) {
    for external in external_dirs {
        let start = PathBuf::from(crate::imports::edges::realpath(external));
        let scope = scope_root(&start, caches).unwrap_or_else(|| current_path.to_path_buf());
        walk_ancestors(&start, &scope, current, above);
    }
}

fn insert_relative_dirs(relative_dirs: &PathSet, current_path: &Path, above: &mut PathMap) {
    for relative in relative_dirs {
        let directory = if relative.is_empty() {
            current_path.to_path_buf()
        } else {
            current_path.join(relative)
        };
        above.entry(directory).or_insert_with(|| relative.clone());
    }
}

fn fallback_manifest_entries(
    relative_dirs: &PathSet,
    external_dirs: &PathSet,
    current_path: &Path,
    current: &str,
    caches: &mut RootCaches,
    mut above: PathMap,
) -> Vec<ManifestEntry> {
    walk_external(external_dirs, current_path, current, caches, &mut above);
    insert_relative_dirs(relative_dirs, current_path, &mut above);
    above
        .into_iter()
        .flat_map(|(directory, relative)| {
            MANIFEST_NAMES.iter().map(move |name| ManifestEntry {
                path: directory.join(*name),
                name: (*name).to_string(),
                relative_dir: relative.clone(),
            })
        })
        .collect()
}

pub(super) fn discover_manifest_entries(paths: &[String], sources: &Sources, current: &str) -> Vec<ManifestEntry> {
    let current_path = PathBuf::from(current);
    let (relative_dirs, external_dirs) = collect_ancestors(paths, sources);
    let mut caches = RootCaches::default();
    let repo_root = repository_root_with(&current_path, Some(&mut caches));
    let stop = scope_root(&current_path, &mut caches).unwrap_or_else(|| current_path.to_path_buf());
    let mut above = PathMap::new();
    walk_ancestors(&current_path, &stop, current, &mut above);
    if let Some(repo_root) = repo_root.as_ref()
        && external_dirs.is_empty()
        && let Some(entries) = git_manifest_entries(repo_root, current, &current_path, &relative_dirs, &above)
    {
        return entries;
    }
    fallback_manifest_entries(
        &relative_dirs,
        &external_dirs,
        &current_path,
        current,
        &mut caches,
        above,
    )
}
