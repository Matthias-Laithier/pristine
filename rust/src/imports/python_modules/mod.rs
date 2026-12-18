mod naming;

pub use naming::{
    MAX_NAMESPACE_DEPTH, PACKAGE_INIT, PARENT_DIRECTORY, PYTHON_SUFFIX, PythonModule, TEST_ROOT_NAMES, dotted_prefixes,
    enclosing_namespace, join_loc, module_loc, package_chain, python_module, shared_depth, sibling_source_roots,
    split_path,
};

use rustc_hash::{FxHashMap, FxHashSet};

use crate::imports::paths::{join as posix_join, normpath};
use crate::imports::python_statements::PythonImport;

use self::naming::src_root;

#[derive(Debug, Default)]
pub struct ModuleIndex {
    pub by_name: FxHashMap<String, Vec<PythonModule>>,
    pub by_location: FxHashMap<String, String>,
    pub parent_modules: FxHashSet<String>,
    pub(super) location_parents: FxHashSet<String>,
}

fn src_alias(module: &PythonModule) -> Option<PythonModule> {
    let stripped = module.name.strip_prefix("src.")?.to_string();
    Some(PythonModule::new(&module.path, stripped, src_root(&module.root)))
}

impl ModuleIndex {
    pub fn new(modules: Vec<PythonModule>) -> Self {
        let mut by_name: FxHashMap<String, Vec<PythonModule>> = FxHashMap::default();
        for module in &modules {
            by_name.entry(module.name.clone()).or_default().push(module.clone());
            if let Some(alias) = src_alias(module) {
                by_name.entry(alias.name.clone()).or_default().push(alias);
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
            .map(|location| location.rsplit_once('/').map_or(".", |(parent, _)| parent).to_string())
            .collect();
        Self {
            by_name,
            by_location,
            parent_modules,
            location_parents,
        }
    }

    fn direct_candidate(candidates: &[PythonModule], importer: &PythonModule, name: &str) -> Option<String> {
        (candidates.len() == 1 && (candidates[0].root == importer.root || name.contains('.')))
            .then(|| candidates[0].path.clone())
    }

    fn root_candidate(candidates: &[PythonModule], importer: &PythonModule) -> Option<String> {
        let alt_root = importer.name.starts_with("src.").then(|| src_root(&importer.root));
        candidates
            .iter()
            .find(|candidate| candidate.root == importer.root || alt_root.as_deref() == Some(candidate.root.as_str()))
            .map(|candidate| candidate.path.clone())
    }

    fn sibling_candidate(candidates: &[PythonModule], importer: &PythonModule) -> Option<String> {
        let sibling_roots = sibling_source_roots(&importer.root);
        if sibling_roots.is_empty() {
            return None;
        }
        let mut hits = candidates
            .iter()
            .filter(|candidate| sibling_roots.contains(&candidate.root));
        let first = hits.next()?;
        hits.next().is_none().then(|| first.path.clone())
    }

    fn closest_candidate(candidates: &[PythonModule], importer: &PythonModule, name: &str) -> Option<String> {
        if !name.contains('.') {
            return None;
        }
        let (depth, closest) = candidates
            .iter()
            .map(|candidate| (shared_depth(&importer.path, &candidate.path), candidate))
            .max_by_key(|(depth, _)| *depth)?;
        let unique = candidates
            .iter()
            .filter(|candidate| shared_depth(&importer.path, &candidate.path) == depth)
            .take(2)
            .count()
            == 1;
        unique.then(|| closest.path.clone())
    }

    pub fn absolute(&self, importer: &PythonModule, name: &str) -> Option<String> {
        let candidates = self.by_name.get(name)?;
        Self::direct_candidate(candidates, importer, name)
            .or_else(|| Self::root_candidate(candidates, importer))
            .or_else(|| Self::sibling_candidate(candidates, importer))
            .or_else(|| Self::closest_candidate(candidates, importer, name))
    }

    pub(super) fn relative_base(&self, directory: &str, level: usize) -> String {
        if level <= 1 {
            normpath(directory)
        } else {
            let parents = vec![PARENT_DIRECTORY; level - 1].join("/");
            normpath(&posix_join(directory, &parents))
        }
    }

    pub fn relative(&self, importer: &PythonModule, level: usize, name: &str) -> Option<String> {
        let base = self.relative_base(&importer.directory, level);
        let location = join_loc(&base, &name.replace('.', "/"));
        self.by_location.get(&location).cloned()
    }

    pub fn resolve(&self, importer: &PythonModule, level: usize, name: &str) -> Option<String> {
        if level == 0 {
            self.absolute(importer, name)
        } else {
            self.relative(importer, level, name)
        }
    }

    fn member_hit(&self, importer: &PythonModule, name: &str, module: &str, mod_loc: Option<&str>) -> Option<String> {
        if let Some(location) = mod_loc {
            let relative = name.replace('.', "/");
            return self.by_location.get(&join_loc(location, &relative)).cloned();
        }
        let sub = if module.is_empty() {
            name.to_string()
        } else {
            format!("{module}.{name}")
        };
        self.absolute(importer, &sub)
    }

    fn collect(
        &self,
        importer: &PythonModule,
        names: &[String],
        module: &str,
        fallback: Option<String>,
        mod_loc: Option<&str>,
    ) -> Vec<String> {
        let mut seen = FxHashSet::default();
        names
            .iter()
            .filter_map(|name| {
                self.member_hit(importer, name, module, mod_loc)
                    .or_else(|| fallback.clone())
            })
            .filter(|target| seen.insert(target.clone()))
            .collect()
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
        let mod_loc = join_loc(&base, &module.replace('.', "/"));
        let fallback = self.by_location.get(&mod_loc).cloned();
        if !self.location_parents.contains(&mod_loc) {
            return fallback.into_iter().collect();
        }
        self.collect(importer, names, module, fallback, Some(&mod_loc))
    }
}
