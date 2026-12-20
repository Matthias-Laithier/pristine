use std::path::{Component, Path, PathBuf};

use rustc_hash::FxHashMap;

use crate::files::git::{GIT_ENTRY, repository_root};
use crate::files::paths::{PathResolver, current_dir, join_path};

pub(super) type Names = Vec<(String, String)>;
pub(super) type Roots = FxHashMap<PathBuf, Names>;

fn relative(location: &Path, root: &Path) -> String {
    let format = |path: &Path| {
        if path.as_os_str().is_empty() {
            ".".to_string()
        } else {
            path.to_string_lossy().into_owned()
        }
    };
    if let Ok(stripped) = location.strip_prefix(root) {
        return format(stripped);
    }
    let left: Vec<_> = location.components().collect();
    let right: Vec<_> = root.components().collect();
    let common = left.iter().zip(&right).take_while(|(l, r)| l == r).count();
    let mut path = PathBuf::new();
    for _ in right[common..]
        .iter()
        .filter(|component| matches!(component, Component::Normal(_)))
    {
        path.push("..");
    }
    for component in &left[common..] {
        path.push(component.as_os_str());
    }
    format(&path)
}

fn cached_repository_root(parent: &Path, cache: &mut FxHashMap<PathBuf, Option<PathBuf>>) -> Option<PathBuf> {
    if let Some(found) = cache.get(parent) {
        return found.clone();
    }
    if parent.as_os_str().is_empty() {
        let found = repository_root(parent);
        cache.insert(parent.to_path_buf(), found.clone());
        return found;
    }
    let mut visited = Vec::new();
    let mut found = None;
    for ancestor in parent.ancestors() {
        if let Some(cached) = cache.get(ancestor) {
            found = cached.clone();
            break;
        }
        visited.push(ancestor.to_path_buf());
        if ancestor.join(GIT_ENTRY).exists() {
            found = Some(ancestor.to_path_buf());
            break;
        }
    }
    for ancestor in visited {
        cache.insert(ancestor, found.clone());
    }
    found
}

pub(super) fn group_roots(migrations: &[String]) -> Roots {
    let resolver = PathResolver::with_cache_ancestors();
    let cwd = current_dir();
    let mut roots: FxHashMap<PathBuf, Option<PathBuf>> = FxHashMap::default();
    let mut by_root = Roots::default();
    for path in migrations {
        let location = resolver.resolve(&join_path(&cwd, path), None, None);
        let location = Path::new(&location);
        let parent = location.parent().unwrap_or(Path::new(""));
        if let Some(root) = cached_repository_root(parent, &mut roots) {
            by_root
                .entry(root.clone())
                .or_default()
                .push((path.clone(), relative(location, &root)));
        }
    }
    by_root
}
