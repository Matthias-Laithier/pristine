use rustc_hash::FxHashSet;

use crate::imports::paths::{join as posix_join, normpath};
use crate::imports::python_statements::PythonImport;

pub const MAX_NAMESPACE_DEPTH: usize = 3;
pub const TEST_ROOT_NAMES: &[&str] = &["tests", "test"];
pub const PACKAGE_INIT: &str = "__init__.py";
pub const PYTHON_SUFFIX: &str = ".py";
pub const PARENT_DIRECTORY: &str = "..";

pub use crate::imports::paths::split as split_path;

pub fn join_loc(base: &str, relative: &str) -> String {
    if relative.is_empty() {
        return base.to_string();
    }
    if relative.contains("//") {
        return normpath(&posix_join(base, relative));
    }
    if base == "." {
        relative.to_string()
    } else if base == "/" {
        format!("/{relative}")
    } else {
        format!("{base}/{relative}")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PythonModule {
    pub path: String,
    pub name: String,
    pub root: String,
    pub directory: String,
}

impl PythonModule {
    pub fn new(path: impl Into<String>, name: impl Into<String>, root: impl Into<String>) -> Self {
        let path = path.into();
        let directory = split_path(&path).0.to_string();
        Self {
            path,
            name: name.into(),
            root: root.into(),
            directory,
        }
    }
}

fn insert_prefix_chain(prefixes: &mut FxHashSet<String>, module: &str) {
    let mut module = module;
    while !module.is_empty() && !prefixes.contains(module) {
        prefixes.insert(module.to_string());
        module = module.rsplit_once('.').map(|(parent, _)| parent).unwrap_or("");
    }
}

pub fn dotted_prefixes<'a>(imports: impl IntoIterator<Item = &'a PythonImport>) -> FxHashSet<String> {
    let mut prefixes = FxHashSet::default();
    for statement in imports {
        if statement.level != 0 || statement.module.is_empty() {
            continue;
        }
        for name in &statement.names {
            prefixes.insert(format!("{}.{}", statement.module, name));
        }
        insert_prefix_chain(&mut prefixes, &statement.module);
    }
    prefixes
}

pub fn package_chain(path: &str, package_directories: &FxHashSet<String>) -> (String, Vec<String>) {
    let (mut directory, base) = split_path(path);
    let mut parts: Vec<String> = if base == PACKAGE_INIT {
        Vec::new()
    } else {
        vec![base[..base.len().saturating_sub(PYTHON_SUFFIX.len())].to_string()]
    };
    while !directory.is_empty() && package_directories.contains(directory) {
        let (parent, name) = split_path(directory);
        directory = parent;
        parts.push(name.to_string());
    }
    parts.reverse();
    (directory.to_string(), parts)
}

pub fn enclosing_namespace(root: &str, top_level: &str, imported_prefixes: &FxHashSet<String>) -> (String, String) {
    let mut best_root = root.to_string();
    let mut directory = root.to_string();
    let mut prefix = String::new();
    let mut namespace = String::new();
    for _ in 0..MAX_NAMESPACE_DEPTH {
        let (parent, name) = split_path(&directory);
        if name.is_empty() {
            break;
        }
        let next_dir = parent.to_string();
        prefix = format!("{name}.{prefix}");
        directory = next_dir;
        if imported_prefixes.contains(&format!("{prefix}{top_level}")) {
            best_root = directory.clone();
            namespace = prefix.clone();
        }
    }
    (best_root, namespace)
}

pub fn python_module(
    path: &str,
    package_directories: &FxHashSet<String>,
    imported_prefixes: &FxHashSet<String>,
) -> Option<PythonModule> {
    let (root, mut parts) = package_chain(path, package_directories);
    if parts.is_empty() {
        return None;
    }
    let top_level = parts.remove(0);
    let (root, namespace) = enclosing_namespace(&root, &top_level, imported_prefixes);
    let mut name = namespace;
    name.push_str(&top_level);
    for part in parts {
        name.push('.');
        name.push_str(&part);
    }
    Some(PythonModule::new(path, name, root))
}

pub fn module_loc(module: &PythonModule) -> String {
    if module.path.ends_with("/__init__.py") || module.path == PACKAGE_INIT {
        normpath(&module.directory)
    } else {
        module.path[..module.path.len().saturating_sub(PYTHON_SUFFIX.len())].to_string()
    }
}

pub fn shared_depth(first: &str, second: &str) -> usize {
    first
        .split('/')
        .zip(second.split('/'))
        .take_while(|(first, second)| first == second)
        .count()
}

pub(super) fn src_root(root: &str) -> String {
    posix_join(root, "src")
}

pub fn sibling_source_roots(root: &str) -> FxHashSet<String> {
    let leading = if root.starts_with('/') { "/" } else { "" };
    let parts: Vec<&str> = root
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect();
    let Some(index) = parts
        .iter()
        .rposition(|part| TEST_ROOT_NAMES.contains(&part.to_lowercase().as_str()))
    else {
        return FxHashSet::default();
    };
    let prefix = format!("{leading}{}", parts[..index].join("/"));
    [src_root(&prefix), prefix].into_iter().collect()
}
