mod git;
pub(super) mod manifest;
mod parse;
pub(super) mod python_roots;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;
use rustc_hash::FxHashMap;

use crate::checks::composition::architecture_b::common::is_test_str;
use crate::files::holds_test_material;
use crate::imports::edges::SourceFile;
use crate::imports::paths::basename;

pub(super) use crate::files::relative_to;

pub(super) type Sources = FxHashMap<String, SourceFile>;
pub(super) type PathSet = BTreeSet<String>;
pub(super) type PathMap = BTreeMap<PathBuf, String>;

pub(super) const PYTHON_INIT: &str = "__init__.py";
pub(super) const MANIFEST_NAMES: &[&str] = &["pyproject.toml", "package.json", "index.html"];
const ROOT_FILE_NAMES: &str = "conftest.py __main__.py main.py app.py cli.py wsgi.py asgi.py index.tsx index.jsx main.tsx main.jsx main.ts main.js App.tsx App.jsx";
const NEXT_APP_STEMS: &str =
    "page layout route loading error not-found template default global-error middleware instrumentation";
static ROOT_DIR: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?:^|/)(?:pages|routes|migrations|alembic|scripts)(?:/|$)").ok());

#[derive(Debug)]
pub(super) struct ManifestEntry {
    pub(super) path: PathBuf,
    pub(super) name: String,
    pub(super) relative_dir: String,
}

fn collect_path_ancestors(path: &str, relative: &mut PathSet, external: &mut PathSet) {
    let Some(slash) = path.rfind('/') else {
        return;
    };
    if slash == 0 {
        external.insert("/".to_string());
        return;
    }
    let mut current = &path[..slash];
    if current.starts_with('/') || current.split('/').any(|part| part == "..") {
        external.insert(current.to_string());
        return;
    }
    while !current.is_empty() && !relative.contains(current) {
        relative.insert(current.to_string());
        current = current
            .rfind('/')
            .filter(|index| *index > 0)
            .map_or("", |index| &current[..index]);
    }
}

pub(super) fn collect_ancestors(paths: &[String], sources: &Sources) -> (PathSet, PathSet) {
    let mut relative = PathSet::from([String::new()]);
    let mut external = PathSet::new();
    for path in paths.iter().chain(sources.keys()) {
        collect_path_ancestors(path, &mut relative, &mut external);
    }
    (relative, external)
}

pub(super) fn walk_ancestors(start: &Path, stop: &Path, current: &str, found: &mut PathMap) {
    let mut current_path = start.to_path_buf();
    while !found.contains_key(&current_path) {
        let text = current_path.to_string_lossy().into_owned();
        let relative = relative_to(&text, current);
        found.insert(
            current_path.clone(),
            if relative == "." { String::new() } else { relative },
        );
        let Some(parent) = current_path.parent() else {
            break;
        };
        if current_path == stop || parent == current_path.as_path() || !current_path.starts_with(stop) {
            break;
        }
        current_path = parent.to_path_buf();
    }
}

fn is_test_dir(parent: &str) -> bool {
    parent.split('/').any(|part| part != "." && holds_test_material(part))
}

fn matches_root_dir<'a>(parent: &'a str, cache: &mut FxHashMap<&'a str, bool>) -> bool {
    if parent.is_empty() {
        return false;
    }
    *cache.entry(parent).or_insert_with(|| {
        ROOT_DIR
            .as_ref()
            .is_some_and(|pattern| pattern.is_match(&parent.to_lowercase()))
    })
}

fn is_path_root<'a>(path: &'a str, dir_cache: &mut FxHashMap<&'a str, bool>) -> Option<bool> {
    let slash = path.rfind('/');
    let name = basename(path);
    let parent = slash.filter(|index| *index > 0).map_or("", |index| &path[..index]);
    if name == "conftest.py" {
        return (parent.is_empty() || !is_test_dir(parent)).then_some(true);
    }
    let (stem, extension) = name
        .rfind('.')
        .map_or(("", name), |index| (&name[..index], &name[index + 1..]));
    let named_root = ROOT_FILE_NAMES.split(' ').any(|root| root == name)
        || (NEXT_APP_STEMS.split(' ').any(|candidate| candidate == stem)
            && matches!(extension, "ts" | "tsx" | "js" | "jsx"))
        || (!extension.is_empty() && stem.contains('.') && name.to_lowercase().contains(".config."))
        || matches_root_dir(parent, dir_cache);
    ((named_root || path.ends_with(".py")) && !is_test_str(path)).then_some(named_root)
}

pub(super) fn discover_fast_roots(sources: &Sources, has_edges: bool, manifest: PathSet) -> (PathSet, Vec<String>) {
    if !has_edges && manifest.is_empty() {
        return (PathSet::new(), Vec::new());
    }
    let mut roots = manifest;
    let mut python_candidates = Vec::new();
    let mut dir_cache: FxHashMap<&str, bool> = FxHashMap::default();
    let mut source_paths: Vec<&String> = sources.keys().collect();
    source_paths.sort_unstable();
    for path in source_paths {
        if roots.contains(path) {
            continue;
        }
        match is_path_root(path, &mut dir_cache) {
            Some(true) => {
                roots.insert(path.clone());
            }
            Some(false) => python_candidates.push(path.clone()),
            None => {}
        }
    }
    (roots, python_candidates)
}
