mod manifest;

use std::sync::Arc;

use rayon::prelude::*;
use rustc_hash::FxHashMap;

use super::super::common::{ends_with_ignore_ascii_case, is_declaration_name, production_text_at};
use super::CHECK_ID;
use crate::files::path_roles::{TEST_FILE_NAME, holds_test_material};
use crate::files::paths::{FileStat, PathResolver, discovered_file_stats, discovery_resolver};
use crate::imports::paths::{dirname, join};
use crate::imports::script_imports::specifiers::script_external_imports;
use crate::imports::script_imports::targets::SCRIPT_SUFFIXES;
use crate::imports::script_imports::tsconfig::{TsConfigLookup, active_tsconfig_lookup};
use crate::reports::findings::{Finding, Severity};
use crate::reports::outcomes::{Outcome, ScriptSpecifierRecord};
use manifest::contains_ignore_ascii_case;
use manifest::{PackageDeps, ScriptContext, external_package, find_package_deps, is_alias, unresolved_package};

fn script_directory(path: &str) -> Option<&str> {
    let (directory, name) = path.rsplit_once('/').unwrap_or(("", path));
    if !SCRIPT_SUFFIXES
        .iter()
        .any(|suffix| ends_with_ignore_ascii_case(name, suffix))
        || is_declaration_name(name)
        || !name.trim_start_matches('.').contains('.')
        || contains_ignore_ascii_case(name, ".config.")
        || contains_ignore_ascii_case(name, ".stories.")
        || (name.contains("test") || name.contains("spec") || name.contains(".cy.")) && TEST_FILE_NAME.is_match(name)
    {
        return None;
    }
    let trimmed = directory.trim_end_matches('/');
    Some(if trimmed.is_empty() { directory } else { trimmed })
}

fn eligible_paths(paths: &[String]) -> Vec<(&str, &str)> {
    let mut eligible: Vec<(&str, &str)> = paths
        .iter()
        .filter_map(|path| script_directory(path).map(|directory| (path.as_str(), directory)))
        .collect();
    eligible.sort_unstable_by(|left, right| left.0.cmp(right.0));
    eligible.dedup_by(|left, right| left.0 == right.0);
    eligible
}

struct ContextEnvironment<'a> {
    current: &'a str,
    resolver: PathResolver,
    stats: Option<FxHashMap<String, FileStat>>,
    outcomes: &'a FxHashMap<String, Outcome>,
}

fn excluded_directory(relative_dir: &str) -> bool {
    relative_dir
        .split('/')
        .any(|part| matches!(part.to_lowercase().as_str(), "scripts" | "vite-plugins") || holds_test_material(part))
}

fn resolved_directory(path: &str, environment: &ContextEnvironment<'_>) -> Option<String> {
    let absolute = join(environment.current, path);
    let symlink = environment
        .stats
        .as_ref()
        .is_some_and(|items| items.contains_key(&absolute))
        .then_some(false);
    let resolved = environment.resolver.resolve(&absolute, symlink, None);
    let directory = dirname(&resolved).to_string();
    (!directory.is_empty()).then_some(directory)
}

type PackageCache = FxHashMap<String, Option<Arc<PackageDeps>>>;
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
    let deps = cache
        .entry(directory.clone())
        .or_insert_with(|| find_package_deps(&directory))
        .clone()?;
    let config = lookup.find(&join(environment.current, relative_dir), None);
    Some(Arc::new(ScriptContext { deps, config }))
}

fn issue_entry(specifier: &str, line: usize, context: &ScriptContext) -> Option<(String, (Severity, String, usize))> {
    let package = unresolved_package(specifier, context)?;
    if is_alias(specifier, context) {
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
        specs
            .iter()
            .all(|(specifier, _)| unresolved_package(specifier, context).is_none())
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

pub(crate) fn check_at_with_outcomes(
    paths: &[String],
    current: &str,
    outcomes: &FxHashMap<String, Outcome>,
) -> Vec<Finding> {
    active_tsconfig_lookup(|lookup| {
        let environment = ContextEnvironment {
            current,
            resolver: discovery_resolver(current),
            stats: discovered_file_stats(),
            outcomes,
        };
        let mut packages = PackageCache::default();
        let mut contexts = ContextCache::default();
        let work = collect_work(paths, &environment, lookup, &mut packages, &mut contexts);
        work.par_iter()
            .flat_map_iter(|(path, context)| exact_findings(path, context, current).into_iter())
            .collect()
    })
}
