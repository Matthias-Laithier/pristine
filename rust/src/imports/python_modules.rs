//! Python module naming and import target resolution.

use rustc_hash::{FxHashMap, FxHashSet};

use crate::imports::paths::{join as posix_join, normpath};
use crate::imports::python_statements::PythonImport;

pub const PACKAGE_INIT: &str = "__init__.py";
pub const PYTHON_SUFFIX: &str = ".py";
pub const PARENT_DIRECTORY: &str = "..";
pub const MAX_NAMESPACE_DEPTH: usize = 3;
pub const TEST_ROOT_NAMES: &[&str] = &["tests", "test"];

/// Split a repository path into `(directory, basename)` with `posixpath.split`
/// semantics except for the leading-slash shortening used by the module code.
pub fn split_path(path: &str) -> (&str, &str) {
    match path.rfind('/') {
        None => ("", path),
        Some(0) => ("/", &path[1..]),
        Some(slash) => {
            if path.as_bytes()[slash - 1] != b'/' {
                (&path[..slash], &path[slash + 1..])
            } else {
                crate::imports::paths::split(path)
            }
        }
    }
}

/// `_join_loc`: join a module location without normalising the common case.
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

pub fn dotted_prefixes<'a>(imports: impl IntoIterator<Item = &'a PythonImport>) -> FxHashSet<String> {
    let mut prefixes = FxHashSet::default();
    for statement in imports {
        if statement.level != 0 || statement.module.is_empty() {
            continue;
        }
        for name in &statement.names {
            prefixes.insert(format!("{}.{}", statement.module, name));
        }
        let mut module = statement.module.as_str();
        while !module.is_empty() && !prefixes.contains(module) {
            prefixes.insert(module.to_string());
            module = module.rsplit_once('.').map(|(parent, _)| parent).unwrap_or("");
        }
    }
    prefixes
}

/// Walk up package directories collecting module path components.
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

/// Detect an implicit namespace package imported as a dotted prefix.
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

pub fn sibling_source_roots(root: &str) -> FxHashSet<String> {
    let leading = if root.starts_with('/') { "/" } else { "" };
    let parts: Vec<&str> = root
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect();
    for index in (0..parts.len()).rev() {
        if TEST_ROOT_NAMES.contains(&parts[index].to_lowercase().as_str()) {
            let prefix = format!("{leading}{}", parts[..index].join("/"));
            let mut roots = FxHashSet::default();
            roots.insert(if prefix.is_empty() {
                String::from("src")
            } else {
                posix_join(&prefix, "src")
            });
            roots.insert(prefix);
            return roots;
        }
    }
    FxHashSet::default()
}

#[derive(Debug, Default)]
pub struct ModuleIndex {
    pub by_name: FxHashMap<String, Vec<PythonModule>>,
    pub by_location: FxHashMap<String, String>,
    pub parent_modules: FxHashSet<String>,
    location_parents: FxHashSet<String>,
}

impl ModuleIndex {
    pub fn new(modules: Vec<PythonModule>) -> Self {
        let mut by_name: FxHashMap<String, Vec<PythonModule>> = FxHashMap::default();
        for module in &modules {
            by_name.entry(module.name.clone()).or_default().push(module.clone());
            if module.name.starts_with("src.") {
                let src_root = if module.root.is_empty() {
                    String::from("src")
                } else {
                    posix_join(&module.root, "src")
                };
                let stripped = module.name[4..].to_string();
                by_name
                    .entry(stripped.clone())
                    .or_default()
                    .push(PythonModule::new(&module.path, stripped, src_root));
            }
        }
        let by_location: FxHashMap<String, String> = modules
            .iter()
            .map(|module| (module_loc(module), module.path.clone()))
            .collect();
        let parent_modules = by_name
            .keys()
            .filter_map(|name| name.rsplit_once('.').map(|(parent, _)| parent.to_string()))
            .collect();
        let location_parents = by_location
            .keys()
            .map(|location| match location.rsplit_once('/') {
                Some((parent, _)) => parent.to_string(),
                None => String::from("."),
            })
            .collect();
        Self {
            by_name,
            by_location,
            parent_modules,
            location_parents,
        }
    }

    pub fn absolute(&self, importer: &PythonModule, name: &str) -> Option<String> {
        let candidates = self.by_name.get(name)?;
        if candidates.len() == 1 && (candidates[0].root == importer.root || name.contains('.')) {
            return Some(candidates[0].path.clone());
        }
        let alt_root = if importer.name.starts_with("src.") {
            Some(if importer.root.is_empty() {
                String::from("src")
            } else {
                posix_join(&importer.root, "src")
            })
        } else {
            None
        };
        for candidate in candidates {
            if candidate.root == importer.root || alt_root.as_deref() == Some(candidate.root.as_str()) {
                return Some(candidate.path.clone());
            }
        }
        let sibling_roots = sibling_source_roots(&importer.root);
        if !sibling_roots.is_empty() {
            let mut hits: Vec<&String> = candidates
                .iter()
                .filter(|candidate| sibling_roots.contains(&candidate.root))
                .map(|candidate| &candidate.path)
                .collect();
            if hits.len() == 1 {
                return Some(hits.remove(0).clone());
            }
        }
        if !name.contains('.') {
            return None;
        }
        let mut depths: Vec<(usize, &String)> = candidates
            .iter()
            .map(|candidate| (shared_depth(&importer.path, &candidate.path), &candidate.path))
            .collect();
        depths.sort();
        let (closest_depth, closest_path) = depths.last()?;
        if depths.len() == 1 || depths[depths.len() - 2].0 < *closest_depth {
            Some((*closest_path).clone())
        } else {
            None
        }
    }

    fn relative_base(&self, directory: &str, level: usize) -> String {
        if level <= 1 {
            normpath(directory)
        } else {
            let parents = vec![PARENT_DIRECTORY; level - 1].join("/");
            normpath(&posix_join(directory, &parents))
        }
    }

    pub fn relative(&self, importer: &PythonModule, level: usize, name: &str) -> Option<String> {
        let base = self.relative_base(&importer.directory, level);
        let location = if name.is_empty() {
            base
        } else {
            join_loc(&base, &name.replace('.', "/"))
        };
        self.by_location.get(&location).cloned()
    }

    pub fn resolve(&self, importer: &PythonModule, level: usize, name: &str) -> Option<String> {
        if level == 0 {
            self.absolute(importer, name)
        } else {
            self.relative(importer, level, name)
        }
    }

    fn collect(
        &self,
        importer: &PythonModule,
        names: &[String],
        module: &str,
        fallback: Option<String>,
        mod_loc: Option<&str>,
    ) -> Vec<String> {
        let mut resolved = Vec::new();
        let mut seen = FxHashSet::default();
        for name in names {
            let hit = match mod_loc {
                Some(location) => {
                    let relative = if name.contains('.') {
                        name.replace('.', "/")
                    } else {
                        name.clone()
                    };
                    self.by_location.get(&join_loc(location, &relative)).cloned()
                }
                None => {
                    let sub = if module.is_empty() {
                        name.clone()
                    } else {
                        format!("{module}.{name}")
                    };
                    if self.by_name.contains_key(&sub) {
                        self.absolute(importer, &sub)
                    } else {
                        None
                    }
                }
            };
            if let Some(target) = hit.or_else(|| fallback.clone()) {
                if seen.insert(target.clone()) {
                    resolved.push(target);
                }
            }
        }
        resolved
    }

    pub fn targets(&self, importer: &PythonModule, statement: &PythonImport) -> Vec<String> {
        let module = statement.module.as_str();
        let names = statement.names.as_slice();
        if names.is_empty() {
            return self.resolve(importer, statement.level, module).into_iter().collect();
        }
        if statement.level == 0 {
            let fallback = self.absolute(importer, module);
            if !module.is_empty() && !self.parent_modules.contains(module) {
                return fallback.into_iter().collect();
            }
            return self.collect(importer, names, module, fallback, None);
        }
        let base = self.relative_base(&importer.directory, statement.level);
        let mod_loc = if module.is_empty() {
            base
        } else {
            join_loc(&base, &module.replace('.', "/"))
        };
        let fallback = self.by_location.get(&mod_loc).cloned();
        if !self.location_parents.contains(&mod_loc) {
            return fallback.into_iter().collect();
        }
        self.collect(importer, names, module, fallback, Some(&mod_loc))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn module(path: &str, name: &str, root: &str) -> PythonModule {
        PythonModule::new(path, name, root)
    }

    #[test]
    fn dotted_prefixes_collect_module_and_member_paths() {
        let imports = vec![
            PythonImport::new(1, 0, "pkg.mod", ["thing", "other"]),
            PythonImport::new(2, 1, "relative", ["ignored"]),
            PythonImport::new(3, 0, "", ["ignored"]),
        ];
        let prefixes = dotted_prefixes(&imports);
        assert!(prefixes.contains("pkg.mod.thing"));
        assert!(prefixes.contains("pkg.mod"));
        assert!(prefixes.contains("pkg"));
        assert!(!prefixes.contains("relative"));
    }

    #[test]
    fn package_chain_walks_init_directories() {
        let packages: FxHashSet<String> = ["pkg", "pkg/sub", "/abs"].iter().map(|s| s.to_string()).collect();
        assert_eq!(
            package_chain("pkg/sub/mod.py", &packages),
            (
                "".to_string(),
                vec!["pkg".to_string(), "sub".to_string(), "mod".to_string()]
            )
        );
        assert_eq!(
            package_chain("pkg/__init__.py", &packages),
            ("".to_string(), vec!["pkg".to_string()])
        );
        assert_eq!(
            package_chain("/abs/app.py", &packages),
            ("/".to_string(), vec!["abs".to_string(), "app".to_string()])
        );
    }

    #[test]
    fn implicit_namespace_is_detected_from_imported_prefixes() {
        let prefixes: FxHashSet<String> = ["backend.app"].iter().map(|s| s.to_string()).collect();
        assert_eq!(
            enclosing_namespace("backend", "app", &prefixes),
            ("".to_string(), "backend.".to_string())
        );
        assert_eq!(
            enclosing_namespace("", "app", &prefixes),
            (String::new(), String::new())
        );
    }

    #[test]
    fn module_location_uses_package_directory_for_inits() {
        assert_eq!(module_loc(&module("pkg/__init__.py", "pkg", "")), "pkg");
        assert_eq!(module_loc(&module("pkg/mod.py", "pkg.mod", "")), "pkg/mod");
        assert_eq!(module_loc(&module("__init__.py", "root", "")), ".");
    }

    #[test]
    fn shared_depth_counts_common_prefix_components() {
        assert_eq!(shared_depth("a/b/c.py", "a/b/d.py"), 2);
        assert_eq!(shared_depth("a/b.py", "x/y.py"), 0);
        assert_eq!(shared_depth("a/b.py", "a/b.py"), 2);
    }

    #[test]
    fn sibling_source_roots_find_nearest_test_root() {
        let roots = sibling_source_roots("project/tests/unit");
        assert!(roots.contains("project/src"));
        assert!(roots.contains("project"));
        assert!(sibling_source_roots("project/app").is_empty());
    }

    #[test]
    fn module_index_deduplicates_targets() {
        let importer = module("app.py", "app", "");
        let helper = module("pkg/helper.py", "pkg.helper", "");
        let index = ModuleIndex::new(vec![importer.clone(), helper]);
        let statement = PythonImport::new(1, 0, "pkg.helper", ["first", "second", "third"]);
        assert_eq!(index.targets(&importer, &statement), vec!["pkg/helper.py"]);
    }

    #[test]
    fn absolute_import_prefers_matching_root_and_dotted_names() {
        let importer = module("app/main.py", "app.main", "app");
        let local = module("app/util.py", "app.util", "app");
        let vendored = module("vendor/util.py", "app.util", "vendor");
        let index = ModuleIndex::new(vec![importer.clone(), local.clone(), vendored]);
        assert_eq!(index.absolute(&importer, "app.util").as_deref(), Some("app/util.py"));
        assert_eq!(index.absolute(&importer, "util"), None);
    }

    #[test]
    fn relative_targets_resolve_from_package_directory() {
        let importer = module("pkg/sub/main.py", "main", "pkg/sub");
        let sibling = module("pkg/sub/helper.py", "helper", "pkg/sub");
        let package = module("pkg/__init__.py", "pkg", "pkg");
        let index = ModuleIndex::new(vec![importer.clone(), sibling, package]);
        let statement = PythonImport::bare(1, 1, "helper");
        assert_eq!(index.targets(&importer, &statement), vec!["pkg/sub/helper.py"]);
        let parent = PythonImport::bare(1, 2, "");
        assert_eq!(index.targets(&importer, &parent), vec!["pkg/__init__.py"]);
    }

    #[test]
    fn member_imports_collect_submodules_when_module_is_a_package() {
        let importer = module("app/main.py", "app.main", "");
        let package = module("pkg/__init__.py", "pkg", "");
        let first = module("pkg/first.py", "pkg.first", "");
        let index = ModuleIndex::new(vec![importer.clone(), package, first]);
        let statement = PythonImport::new(1, 0, "pkg", ["first", "second"]);
        assert_eq!(
            index.targets(&importer, &statement),
            vec!["pkg/first.py", "pkg/__init__.py"]
        );
    }
}
