mod alias;
mod manifest;
mod paths;

use std::sync::Arc;

use rayon::prelude::*;
use rustc_hash::FxHashMap;

use super::CHECK_ID;
use crate::checks::composition::architecture_b::common::production_text_at;
use crate::files::paths::{FileStat, PathResolver, discovery_resolver, with_discovered_file_stats};
use crate::imports::paths::{dirname, join};
use crate::imports::script_imports::specifiers::script_external_imports;
use crate::imports::script_imports::tsconfig::{TsConfigLookup, active_tsconfig_lookup};
use crate::reports::findings::{Finding, Severity};
use crate::reports::outcomes::{Outcome, ScriptSpecifierRecord};
use alias::{LocalTargetCache, is_alias};
use manifest::{PackageCache, ScriptContext, external_package, find_package_deps_cached, unresolved_package};
use paths::{eligible_paths, excluded_directory};

struct ContextEnvironment<'a> {
    current: &'a str,
    resolver: PathResolver,
    stats: Option<&'a FxHashMap<String, FileStat>>,
    outcomes: &'a FxHashMap<String, Outcome>,
    local_targets: LocalTargetCache,
}

fn resolved_directory(path: &str, environment: &ContextEnvironment<'_>) -> Option<String> {
    let absolute = join(environment.current, path);
    let symlink = environment
        .stats
        .is_some_and(|items| items.contains_key(&absolute))
        .then_some(false);
    let resolved = environment.resolver.resolve(&absolute, symlink, None);
    let directory = dirname(&resolved).to_string();
    (!directory.is_empty()).then_some(directory)
}

type ContextCache = FxHashMap<String, Option<Arc<ScriptContext>>>;

fn context_for(
    path: &str,
    relative_dir: &str,
    environment: &ContextEnvironment<'_>,
    lookup: &mut TsConfigLookup,
    cache: &mut PackageCache,
) -> Option<Arc<ScriptContext>> {
    if excluded_directory(relative_dir) {
        return None;
    }
    let directory = resolved_directory(path, environment)?;
    let deps = find_package_deps_cached(&directory, cache)?;
    let config = lookup.find(&join(environment.current, relative_dir), None);
    let local_targets = Arc::clone(&environment.local_targets);
    Some(Arc::new(ScriptContext {
        deps,
        config,
        local_targets,
    }))
}

fn issue_entry(specifier: &str, line: usize, context: &ScriptContext) -> Option<(String, (Severity, String, usize))> {
    let package = unresolved_package(specifier, context)?;
    if is_alias(specifier, context.config.as_ref(), &context.local_targets) {
        return None;
    }
    let package_ref: &str = package.as_ref();
    let (severity, message) = if context.deps.dev.contains(package_ref) {
        (
            Severity::Error,
            format!("production code imports devDependency '{package_ref}'; move it to dependencies or remove it"),
        )
    } else {
        (
            Severity::Warning,
            format!("imports undeclared package '{package_ref}' not listed in package.json"),
        )
    };
    Some((package.into_owned(), (severity, message, line)))
}

fn file_findings(path: &str, text: &str, context: &ScriptContext) -> Vec<Finding> {
    let mut issues: FxHashMap<String, (Severity, String, usize)> = FxHashMap::default();
    for (specifier, line) in script_external_imports(text, true) {
        if let Some((package, issue)) = issue_entry(&specifier, line, context) {
            issues.entry(package).or_insert(issue);
        }
    }
    issues
        .into_values()
        .map(|(severity, message, line)| Finding::code(path, line, CHECK_ID, severity, message))
        .collect()
}

fn exact_findings(path: &str, context: &ScriptContext, current: &str) -> Vec<Finding> {
    production_text_at(current, path).map_or_else(Vec::new, |text| file_findings(path, &text, context))
}

fn cached_specs<'a>(outcomes: &'a FxHashMap<String, Outcome>, path: &str) -> Option<&'a [ScriptSpecifierRecord]> {
    match outcomes.get(path) {
        Some(Outcome::Checked(checked)) => Some(checked.script_specs.as_slice()),
        _ => None,
    }
}

fn skipped_external(specs: Option<&[ScriptSpecifierRecord]>) -> bool {
    specs.is_some_and(|specs| specs.iter().all(|(specifier, _)| external_package(specifier).is_none()))
}

fn settled(specs: Option<&[ScriptSpecifierRecord]>, context: &ScriptContext) -> bool {
    specs.is_some_and(|specs| {
        specs.iter().all(|(specifier, _)| {
            unresolved_package(specifier, context).is_none()
                || is_alias(specifier, context.config.as_ref(), &context.local_targets)
        })
    })
}

fn collect_work<'a>(
    paths: &'a [String],
    environment: &ContextEnvironment<'_>,
    lookup: &mut TsConfigLookup,
    packages: &mut PackageCache,
    contexts: &mut ContextCache,
) -> Vec<(&'a str, Arc<ScriptContext>)> {
    let mut work = Vec::new();
    for (path, relative_dir) in eligible_paths(paths) {
        let cached = cached_specs(environment.outcomes, path);
        if skipped_external(cached) {
            continue;
        }
        if !contexts.contains_key(relative_dir) {
            let built = context_for(path, relative_dir, environment, lookup, packages);
            contexts.insert(relative_dir.to_string(), built);
        }
        let Some(context) = contexts.get(relative_dir).cloned().flatten() else {
            continue;
        };
        if settled(cached, &context) {
            continue;
        }
        work.push((path, context));
    }
    work
}

fn gather_work<'a>(
    paths: &'a [String],
    current: &str,
    outcomes: &FxHashMap<String, Outcome>,
    lookup: &mut TsConfigLookup,
) -> Vec<(&'a str, Arc<ScriptContext>)> {
    with_discovered_file_stats(|stats| {
        let environment = ContextEnvironment {
            current,
            resolver: discovery_resolver(current),
            stats,
            outcomes,
            local_targets: LocalTargetCache::default(),
        };
        let mut packages = PackageCache::default();
        let mut contexts = ContextCache::default();
        collect_work(paths, &environment, lookup, &mut packages, &mut contexts)
    })
}

pub(crate) fn check_at_with_outcomes(
    paths: &[String],
    current: &str,
    outcomes: &FxHashMap<String, Outcome>,
) -> Vec<Finding> {
    active_tsconfig_lookup(|lookup| {
        let work = gather_work(paths, current, outcomes, lookup);
        work.par_iter()
            .flat_map_iter(|(path, context)| exact_findings(path, context, current).into_iter())
            .collect()
    })
}
