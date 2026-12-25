use std::path::Path;
use std::sync::Arc;

use rustc_hash::{FxHashMap, FxHashSet};

use super::naming::{norm_pkg, parse_req_names, transitives};
use crate::imports::paths::{dirname, join};

const DEV_GROUP_NAMES: &[&str] = &["dev", "test", "tests", "lint", "docs", "typing", "check", "qa"];

pub(super) type DirModulesCache = FxHashMap<String, Arc<FxHashSet<String>>>;

#[derive(Debug, Clone, Default)]
pub(super) struct PyDeps {
    pub(super) runtime: FxHashSet<String>,
    pub(super) dev: FxHashSet<String>,
    pub(super) local: FxHashSet<String>,
}

pub(super) fn dir_module_names_cached(base: &str, cache: &mut DirModulesCache) -> Arc<FxHashSet<String>> {
    if let Some(cached) = cache.get(base) {
        return Arc::clone(cached);
    }
    let loaded = Arc::new(dir_module_names(base));
    cache.insert(base.to_string(), Arc::clone(&loaded));
    loaded
}

fn entry_is_dir(entry: &std::fs::DirEntry) -> bool {
    let Ok(kind) = entry.file_type() else {
        return false;
    };
    kind.is_dir() || (kind.is_symlink() && entry.path().is_dir())
}

pub(super) fn dir_module_names(base: &str) -> FxHashSet<String> {
    let mut names = FxHashSet::default();
    let Ok(entries) = std::fs::read_dir(base) else {
        return names;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        if let Some(stem) = name.strip_suffix(".py") {
            names.insert(norm_pkg(stem));
        } else if entry_is_dir(&entry) {
            names.insert(norm_pkg(&name));
        }
    }
    names
}

fn add_poetry_deps(data: &toml::Table, runtime: &mut FxHashSet<String>, dev: &mut FxHashSet<String>) {
    let Some(poetry) = data
        .get("tool")
        .and_then(toml::Value::as_table)
        .and_then(|tool| tool.get("poetry"))
        .and_then(toml::Value::as_table)
    else {
        return;
    };
    if let Some(dependencies) = poetry.get("dependencies").and_then(toml::Value::as_table) {
        runtime.extend(
            dependencies
                .keys()
                .filter(|name| name.to_lowercase() != "python")
                .map(|name| norm_pkg(name)),
        );
    }
    if let Some(dependencies) = poetry.get("dev-dependencies").and_then(toml::Value::as_table) {
        dev.extend(dependencies.keys().map(|name| norm_pkg(name)));
    }
}

fn add_groups(groups: Option<&toml::Value>, runtime: &mut FxHashSet<String>, dev: &mut FxHashSet<String>) {
    let Some(groups) = groups.and_then(toml::Value::as_table) else {
        return;
    };
    for (group, requirements) in groups {
        let target = if DEV_GROUP_NAMES.contains(&group.to_lowercase().as_str()) {
            &mut *dev
        } else {
            &mut *runtime
        };
        target.extend(parse_req_names(Some(requirements)));
    }
}

fn project_dependencies(data: &toml::Table) -> (FxHashSet<String>, FxHashSet<String>) {
    let project = data.get("project").and_then(toml::Value::as_table);
    let mut runtime = project
        .map(|project| parse_req_names(project.get("dependencies")))
        .unwrap_or_default();
    let mut dev = FxHashSet::default();
    if let Some(name) = project
        .and_then(|project| project.get("name"))
        .and_then(toml::Value::as_str)
        .filter(|name| !name.is_empty())
    {
        runtime.insert(norm_pkg(name));
    }
    add_groups(
        project.and_then(|project| project.get("optional-dependencies")),
        &mut runtime,
        &mut dev,
    );
    add_groups(data.get("dependency-groups"), &mut runtime, &mut dev);
    add_poetry_deps(data, &mut runtime, &mut dev);
    (runtime, dev)
}

fn with_transitives(runtime: &mut FxHashSet<String>) {
    let direct: Vec<String> = runtime.iter().cloned().collect();
    for dependency in direct {
        let names = transitives(&dependency).into_iter().flatten();
        runtime.extend(names.map(|name| (*name).to_string()));
    }
}

pub(super) fn find_pyproject_deps_cached(
    directory: &str,
    cache: &mut FxHashMap<String, Option<Arc<PyDeps>>>,
    dir_modules: &mut DirModulesCache,
) -> Option<Arc<PyDeps>> {
    let mut cursor = directory.to_string();
    let mut visited = Vec::new();
    let found = loop {
        if let Some(cached) = cache.get(&cursor) {
            break cached.clone();
        }
        visited.push(cursor.clone());
        let manifest = join(&cursor, "pyproject.toml");
        if Path::new(&manifest).is_file()
            && let Some(loaded) = load_pyproject_deps(&manifest, dir_modules)
        {
            break Some(Arc::new(loaded));
        }
        let parent = dirname(&cursor).to_string();
        if parent == cursor || Path::new(&join(&cursor, ".git")).exists() {
            break None;
        }
        cursor = parent;
    };
    for dir in visited {
        cache.insert(dir, found.clone());
    }
    found
}

pub(super) fn load_pyproject_deps(path: &str, dir_modules: &mut DirModulesCache) -> Option<PyDeps> {
    let text = std::fs::read_to_string(path).ok()?;
    let document = text.parse::<toml::Value>().ok()?;
    let data = document.as_table()?;
    let (mut runtime, mut dev) = project_dependencies(data);
    if runtime.is_empty() && dev.is_empty() {
        return None;
    }
    with_transitives(&mut runtime);
    let root = dirname(path).to_string();
    dev = dev.difference(&runtime).cloned().collect();
    let mut local = (*dir_module_names_cached(&root, dir_modules)).clone();
    local.extend(
        dir_module_names_cached(&join(&root, "src"), dir_modules)
            .iter()
            .cloned(),
    );
    Some(PyDeps { runtime, dev, local })
}
