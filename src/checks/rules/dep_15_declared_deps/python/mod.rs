mod imports;
mod manifest;
mod naming;
mod paths;

use std::sync::Arc;

use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};

use super::CHECK_ID;
use crate::checks::composition::architecture_b::common::{absolute_path, production_text_at};
use crate::reports::findings::{Finding, Severity};
use crate::reports::outcomes::{Outcome, PythonImportRecord};
use imports::runtime_py_imports;
use manifest::{DirModulesCache, PyDeps, dir_module_names_cached, find_pyproject_deps_cached};
use naming::{STDLIB, matches_declared, norm_pkg};
use paths::eligible_py_paths;

struct PyContext {
    deps: Arc<PyDeps>,
    nearby: Arc<FxHashSet<String>>,
}

type DepsCache = FxHashMap<String, Option<Arc<PyDeps>>>;
type ContextCache = FxHashMap<String, Arc<PyContext>>;

fn context(
    cache: &mut ContextCache,
    dir_modules: &mut DirModulesCache,
    directory: &str,
    deps: Arc<PyDeps>,
) -> Arc<PyContext> {
    cache
        .entry(directory.to_string())
        .or_insert_with(|| {
            Arc::new(PyContext {
                deps,
                nearby: {
                    let mut names = (*dir_module_names_cached(directory, dir_modules)).clone();
                    let parent = crate::imports::paths::dirname(directory).to_string();
                    if parent != directory {
                        names.extend(dir_module_names_cached(&parent, dir_modules).iter().cloned());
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

fn findings_from_roots<'a>(
    path: &str,
    roots: impl Iterator<Item = (&'a str, usize)>,
    context: &PyContext,
) -> Vec<Finding> {
    let mut seen = FxHashSet::default();
    let mut findings = Vec::new();
    for (raw_module, line) in roots {
        if raw_module.is_empty() || STDLIB.contains(raw_module) || !seen.insert(raw_module) {
            continue;
        }
        if let Some((severity, message)) = import_issue(raw_module, context) {
            findings.push(Finding::code(path, line, CHECK_ID, severity, message));
        }
    }
    findings
}

fn exact_findings(path: &str, context: &PyContext, current: &str) -> Vec<Finding> {
    let Some(text) = production_text_at(current, path) else {
        return Vec::new();
    };
    let parsed = runtime_py_imports(&text);
    findings_from_roots(path, parsed.iter().map(|(raw, line)| (raw.as_str(), *line)), context)
}

fn collect_work<'a>(
    paths: &'a [String],
    current: &str,
    outcomes: &FxHashMap<String, Outcome>,
) -> Vec<(&'a str, Arc<PyContext>)> {
    let mut deps_cache = DepsCache::default();
    let mut dir_modules = DirModulesCache::default();
    let mut contexts = ContextCache::default();
    let mut work = Vec::new();
    for (path, relative_dir) in eligible_py_paths(paths) {
        let cached = cached_imports(outcomes, path);
        if skipped(cached, root_may_report) {
            continue;
        }
        let absolute_dir = absolute_path(current, relative_dir);
        let Some(loaded) = find_pyproject_deps_cached(&absolute_dir, &mut deps_cache, &mut dir_modules) else {
            continue;
        };
        if needs_review(cached, loaded.as_ref()) {
            continue;
        }
        let context = context(&mut contexts, &mut dir_modules, &absolute_dir, loaded);
        if reportable(cached, &context) {
            continue;
        }
        work.push((path, context));
    }
    work
}

pub(crate) fn check_at_with_outcomes(
    paths: &[String],
    current: &str,
    outcomes: &FxHashMap<String, Outcome>,
) -> Vec<Finding> {
    let work = collect_work(paths, current, outcomes);
    work.par_iter()
        .flat_map_iter(|(path, context)| exact_findings(path, context, current).into_iter())
        .collect()
}
