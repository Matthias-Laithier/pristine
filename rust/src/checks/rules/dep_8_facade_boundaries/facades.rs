use super::definition::{
    Facade, FacadeKey, FacadeKind, PYTHON_INIT, Potential, Resolved, SCRIPT_EXPORT, SCRIPT_LINE_EXPORT, SCRIPT_NOISE,
    Sources, dir_of, stem_of,
};
use super::python_facades::python_exports;
use super::rust_facades::{parse_rust_imports, rust_facade_exports, uses_rust_facade_imports};
use crate::checks::composition::architecture_a::common::path_name;
use crate::imports::edges::ImportEdge;
use crate::imports::python_statements::{PythonImport, python_imports};
use crate::imports::rust_imports::RustImport;
use crate::reports::outcomes::Outcome;
use rustc_hash::{FxHashMap, FxHashSet};
use std::rc::Rc;
pub struct FacadeContext<'a> {
    pub potential: Potential,
    resolved: Resolved,
    sources: &'a Sources,
    outcomes: &'a FxHashMap<String, Outcome>,
    imports: FxHashMap<String, Vec<PythonImport>>,
    rust_imports: FxHashMap<String, Vec<RustImport>>,
}
fn script_facade(text: &str) -> bool {
    if !text.contains("export") {
        return false;
    }
    if !text.contains("/*")
        && !text.contains('`')
        && SCRIPT_LINE_EXPORT.as_ref().is_some_and(|regex| regex.is_match(text))
    {
        return true;
    }
    let (Some(noise), Some(export)) = (SCRIPT_NOISE.as_ref(), SCRIPT_EXPORT.as_ref()) else {
        return false;
    };
    export.is_match(&noise.replace_all(text, " "))
}
fn facade_child(target: &str, facade_dir: &str) -> String {
    let target_dir = dir_of(target);
    let target_name = path_name(target);
    let stem = stem_of(target_name);
    if target_dir == facade_dir {
        return stem.to_string();
    }
    if target_name == PYTHON_INIT && dir_of(&target_dir) == facade_dir {
        return path_name(&target_dir).to_string();
    }
    String::new()
}
fn matches_python_facade(
    line: usize,
    module: &str,
    names: &[String],
    edge_line: usize,
    child: &str,
    package: &str,
    suffix: &str,
) -> bool {
    line == edge_line && names.iter().any(|name| name == child) && (module == package || module.ends_with(suffix))
}
impl<'a> FacadeContext<'a> {
    pub fn new(potential: Potential, sources: &'a Sources, outcomes: &'a FxHashMap<String, Outcome>) -> Self {
        FacadeContext {
            potential,
            resolved: FxHashMap::default(),
            sources,
            outcomes,
            imports: FxHashMap::default(),
            rust_imports: FxHashMap::default(),
        }
    }
    fn facade_of(&self, path: &str, directory: &str, kind: FacadeKind) -> Option<Facade> {
        let source = self.sources.get(path)?;
        let text = source.text();
        match kind {
            FacadeKind::Python => {
                let exports = python_exports(text, path_name(directory));
                (!exports.is_empty()).then(|| (path.to_string(), exports))
            }
            FacadeKind::Script => script_facade(text).then(|| (path.to_string(), FxHashSet::default())),
            FacadeKind::Rust => rust_facade_exports(text).map(|exports| (path.to_string(), exports)),
        }
    }
    pub fn resolve(&mut self, key: &FacadeKey) -> Option<Rc<Facade>> {
        if let Some(cached) = self.resolved.get(key) {
            return cached.clone();
        }
        let (directory, kind) = key;
        let mut candidates = self.potential.get(key).cloned().unwrap_or_default();
        if candidates.len() > 1 {
            candidates.sort();
        }
        let found = candidates
            .iter()
            .rev()
            .find_map(|path| self.facade_of(path, directory, *kind))
            .map(Rc::new);
        self.resolved.insert(key.clone(), found.clone());
        found
    }
    pub fn uses_rust(&mut self, edge: &ImportEdge, facade_dir: &str, exports: &FxHashSet<String>) -> bool {
        if !edge.source.ends_with(".rs") || exports.is_empty() {
            return false;
        }
        if let Some(Outcome::Checked(checked)) = self.outcomes.get(&edge.source) {
            return uses_rust_facade_imports(&checked.rust_imports, edge, facade_dir, exports);
        }
        let Some(source) = self.sources.get(&edge.source) else {
            return false;
        };
        let imports = self
            .rust_imports
            .entry(edge.source.clone())
            .or_insert_with(|| parse_rust_imports(source));
        uses_rust_facade_imports(imports, edge, facade_dir, exports)
    }

    pub fn uses_python(&mut self, edge: &ImportEdge, facade_dir: &str, exports: &FxHashSet<String>) -> bool {
        if !edge.source.ends_with(".py") || exports.is_empty() {
            return false;
        }
        let child = facade_child(&edge.target, facade_dir);
        if child.is_empty() || !exports.contains(&child) {
            return false;
        }
        let package = path_name(facade_dir);
        let suffix = format!(".{package}");
        if let Some(Outcome::Checked(checked)) = self.outcomes.get(&edge.source) {
            return checked.py_imports.iter().any(|(line, _, m, names)| {
                matches_python_facade(*line, m, names, edge.line, &child, package, &suffix)
            });
        }
        let Some(source) = self.sources.get(&edge.source) else {
            return false;
        };
        let imports = self
            .imports
            .entry(edge.source.clone())
            .or_insert_with(|| python_imports(source.text()));
        imports
            .iter()
            .any(|s| matches_python_facade(s.line, &s.module, &s.names, edge.line, &child, package, &suffix))
    }
}
