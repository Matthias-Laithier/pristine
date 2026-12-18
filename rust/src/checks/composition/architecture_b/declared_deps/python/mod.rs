mod imports;
mod manifest;
mod naming;

use std::sync::Arc;

use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};

use super::super::common::{absolute_path, production_text_at};
use super::CHECK_ID;
use crate::files::path_roles::{PYTEST_CONFTEST, TEST_FILE_NAME, holds_test_material};
use crate::reports::findings::{Finding, Severity};
use crate::reports::outcomes::{Outcome, PythonImportRecord};
use imports::runtime_py_imports;
use manifest::{PyDeps, dir_module_names, find_pyproject_deps};
use naming::{STDLIB, matches_declared, norm_pkg};

const EXEMPT_DIRS: &str = "scripts migrations alembic docs examples benchmarks tools";
const EXEMPT_FILES: &str = "tasks.py noxfile.py fabfile.py setup.py manage.py";

fn exempt_directory(directory: &str) -> bool {
    directory.split('/').any(|part| {
        !part.is_empty()
            && (EXEMPT_DIRS.split(' ').any(|exempt| exempt == part.to_lowercase()) || holds_test_material(part))
    })
}

fn exempt_path(directory: &str, name: &str) -> bool {
    name == PYTEST_CONFTEST
        || EXEMPT_FILES.split(' ').any(|exempt| exempt == name)
        || TEST_FILE_NAME.is_match(name)
        || exempt_directory(directory)
}

fn eligible_py_paths(paths: &[String]) -> Vec<(&str, &str)> {
    let unique: FxHashSet<&str> = paths.iter().map(String::as_str).collect();
    let mut sorted: Vec<&str> = unique.into_iter().collect();
    sorted.sort_unstable();
    sorted
        .into_iter()
        .filter_map(|path| {
            if !path.ends_with(".py") {
                return None;
            }
            let (directory, name) = path.rsplit_once('/').unwrap_or(("", path));
            if exempt_path(directory, name) {
                return None;
            }
            Some((path, directory))
        })
        .collect()
}

struct PyContext {
    deps: Arc<PyDeps>,
    nearby: Arc<FxHashSet<String>>,
}

type DepsCache = FxHashMap<String, Option<Arc<PyDeps>>>;
type ContextCache = FxHashMap<String, Arc<PyContext>>;

fn deps(cache: &mut DepsCache, directory: &str) -> Option<Arc<PyDeps>> {
    cache
        .entry(directory.to_string())
        .or_insert_with(|| find_pyproject_deps(directory))
        .clone()
}

fn context(cache: &mut ContextCache, directory: &str, deps: Arc<PyDeps>) -> Arc<PyContext> {
    cache
        .entry(directory.to_string())
        .or_insert_with(|| {
            Arc::new(PyContext {
                deps,
                nearby: {
                    let mut names = dir_module_names(directory);
                    let parent = crate::imports::paths::dirname(directory).to_string();
                    if parent != directory {
                        names.extend(dir_module_names(&parent));
                    }
                    Arc::new(names)
                },
            })
        })
        .clone()
}

fn import_issue(raw_module: &str, context: &PyContext) -> Option<(Severity, String)> {
    let normalized = norm_pkg(raw_module);
    if context.deps.local.contains(&normalized)
        || context.nearby.contains(&normalized)
        || matches_declared(&normalized, &context.deps.runtime)
    {
        return None;
    }
    if matches_declared(&normalized, &context.deps.dev) {
        let message = format!(
            "production code imports dev dependency '{raw_module}'; move it to [project.dependencies] or remove it"
        );
        return Some((Severity::Error, message));
    }
    if context.deps.runtime.is_empty() {
        return None;
    }
    let message = format!("imports undeclared Python package '{raw_module}' not listed in pyproject.toml");
    Some((Severity::Warning, message))
}

fn root_may_report(root: &str) -> bool {
    !root.is_empty() && (!root.is_ascii() || !STDLIB.contains(root))
}

fn root_needs_review(root: &str, deps: &PyDeps) -> bool {
    root_may_report(root)
        && (!root.is_ascii() || {
            let normalized = norm_pkg(root);
            !deps.local.contains(&normalized) && !matches_declared(&normalized, &deps.runtime)
        })
}

fn root_is_reportable(root: &str, context: &PyContext) -> bool {
    root_may_report(root) && (!root.is_ascii() || import_issue(root, context).is_some())
}

fn skipped(imports: Option<&[PythonImportRecord]>, predicate: impl Fn(&str) -> bool) -> bool {
    imports.is_some_and(|imports| {
        !imports
            .iter()
            .any(|(_, level, module, _)| *level == 0 && predicate(module.split('.').next().unwrap_or("")))
    })
}

fn needs_review(imports: Option<&[PythonImportRecord]>, deps: &PyDeps) -> bool {
    skipped(imports, |root| root_needs_review(root, deps))
}

fn reportable(imports: Option<&[PythonImportRecord]>, context: &PyContext) -> bool {
    skipped(imports, |root| root_is_reportable(root, context))
}

fn cached_imports<'a>(outcomes: &'a FxHashMap<String, Outcome>, path: &str) -> Option<&'a [PythonImportRecord]> {
    match outcomes.get(path) {
        Some(Outcome::Checked(checked)) => Some(checked.py_imports.as_slice()),
        _ => None,
    }
}

fn file_findings(path: &str, text: &str, context: &PyContext) -> Vec<Finding> {
    let mut seen = FxHashSet::default();
    let mut findings = Vec::new();
    for (raw_module, line) in runtime_py_imports(text) {
        if STDLIB.contains(raw_module.as_str()) || !seen.insert(raw_module.clone()) {
            continue;
        }
        let Some((severity, message)) = import_issue(&raw_module, context) else {
            continue;
        };
        findings.push(Finding::code(path, line, CHECK_ID, severity, message));
    }
    findings
}

fn exact_findings(path: &str, context: &PyContext, current: &str) -> Vec<Finding> {
    production_text_at(current, path).map_or_else(Vec::new, |text| file_findings(path, &text, context))
}

pub(crate) fn check_at_with_outcomes(
    paths: &[String],
    current: &str,
    outcomes: &FxHashMap<String, Outcome>,
) -> Vec<Finding> {
    let mut deps_cache = DepsCache::default();
    let mut contexts = ContextCache::default();
    let mut work = Vec::new();
    for (path, relative_dir) in eligible_py_paths(paths) {
        let cached = cached_imports(outcomes, path);
        if skipped(cached, root_may_report) {
            continue;
        }
        let absolute_dir = absolute_path(current, relative_dir);
        let Some(loaded) = deps(&mut deps_cache, &absolute_dir) else {
            continue;
        };
        if needs_review(cached, loaded.as_ref()) {
            continue;
        }
        let context = context(&mut contexts, &absolute_dir, loaded);
        if reportable(cached, &context) {
            continue;
        }
        work.push((path, context));
    }
    work.par_iter()
        .flat_map_iter(|(path, context)| exact_findings(path, context, current).into_iter())
        .collect()
}
