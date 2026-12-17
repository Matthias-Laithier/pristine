use std::path::Path;
use std::sync::Arc;

use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};

use super::super::common::read_text_at;
use super::CHECK_ID;
use crate::files::path_roles::{TEST_FILE_NAME, holds_test_material};
use crate::files::paths::{discovered_file_stats, discovery_resolver};
use crate::files::{classification::is_generated, paths::PathResolver};
use crate::imports::paths::{dirname, join, normpath};
use crate::imports::script_imports::specifiers::script_external_imports;
use crate::imports::script_imports::targets::{SCRIPT_SUFFIXES, candidate_paths};
use crate::imports::script_imports::tsconfig::find_ts_config;
use crate::imports::script_imports::tsconfig_loader::{TsPathConfig, TsPathRule};
use crate::reports::findings::{Finding, Severity};
use crate::reports::outcomes::{CheckedOutcome, Outcome};

const DECLARATION_SUFFIXES: &[&str] = &[".d.ts", ".d.mts", ".d.cts"];
const SKIP_PREFIXES: &[&str] = &[
    "node:", "virtual:", "bun:", "http://", "https://", "data:", "file:", "#", "/",
];
const NODE_BUILTINS: &[&str] = &[
    "assert",
    "async_hooks",
    "buffer",
    "child_process",
    "cluster",
    "console",
    "constants",
    "crypto",
    "dgram",
    "diagnostics_channel",
    "dns",
    "domain",
    "events",
    "fs",
    "http",
    "http2",
    "https",
    "inspector",
    "module",
    "net",
    "os",
    "path",
    "perf_hooks",
    "process",
    "punycode",
    "querystring",
    "readline",
    "repl",
    "stream",
    "string_decoder",
    "sys",
    "timers",
    "tls",
    "trace_events",
    "tty",
    "url",
    "util",
    "v8",
    "vm",
    "wasi",
    "worker_threads",
    "zlib",
];

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct PackageDeps {
    name: String,
    runtime: FxHashSet<String>,
    dev: FxHashSet<String>,
}

#[derive(Debug, Clone)]
struct ScriptContext {
    deps: PackageDeps,
    config: Option<TsPathConfig>,
}

type ChainCache = FxHashMap<String, (Option<PackageDeps>, FxHashSet<String>)>;

fn eligible_paths(paths: &[String]) -> Vec<(String, String)> {
    let unique: FxHashSet<String> = paths.iter().cloned().collect();
    let mut sorted: Vec<String> = unique.into_iter().collect();
    sorted.sort_unstable();
    sorted
        .into_iter()
        .filter_map(|path| {
            let (directory, slash, name) = match path.rfind('/') {
                Some(index) => (&path[..index], "/", &path[index + 1..]),
                None => ("", "", path.as_str()),
            };
            let lower = name.to_lowercase();
            if !SCRIPT_SUFFIXES.iter().any(|suffix| lower.ends_with(suffix))
                || DECLARATION_SUFFIXES.iter().any(|suffix| lower.ends_with(suffix))
            {
                return None;
            }
            if !name.trim_start_matches('.').contains('.')
                || lower.contains(".config.")
                || lower.contains(".stories.")
                || TEST_FILE_NAME.is_match(name)
            {
                return None;
            }
            let trimmed = directory.trim_end_matches('/');
            let relative = if trimmed.is_empty() {
                format!("{directory}{slash}")
            } else {
                trimmed.to_string()
            };
            Some((path, relative))
        })
        .collect()
}

fn dep_keys(data: &serde_json::Map<String, serde_json::Value>, key: &str) -> FxHashSet<String> {
    data.get(key)
        .and_then(serde_json::Value::as_object)
        .map(|entry| entry.keys().cloned().collect())
        .unwrap_or_default()
}

fn load_package_json(path: &str) -> Option<PackageDeps> {
    let text = std::fs::read_to_string(path).ok()?;
    let raw = serde_json::from_str::<serde_json::Value>(&text).ok()?;
    let data = raw.as_object()?;
    let name = data
        .get("name")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
        .to_string();
    let mut runtime = dep_keys(data, "dependencies");
    runtime.extend(dep_keys(data, "peerDependencies"));
    runtime.extend(dep_keys(data, "optionalDependencies"));
    Some(PackageDeps {
        name,
        runtime,
        dev: dep_keys(data, "devDependencies"),
    })
}

fn find_package_deps(directory: &str, cache: &mut ChainCache) -> Option<PackageDeps> {
    let mut trail = Vec::new();
    let mut current = directory.to_string();
    let mut deps = None;
    let mut inherited = FxHashSet::default();
    loop {
        if let Some((cached_deps, cached_inherited)) = cache.get(&current) {
            deps = cached_deps.clone();
            inherited = cached_inherited.clone();
            break;
        }
        trail.push(current.clone());
        let parent = dirname(&current).to_string();
        if parent == current || Path::new(&join(&current, ".git")).exists() {
            break;
        }
        current = parent;
    }
    for node in trail.iter().rev() {
        let manifest = join(node, "package.json");
        if Path::new(&manifest).is_file()
            && let Some(loaded) = load_package_json(&manifest)
        {
            inherited.extend(loaded.runtime.iter().cloned());
            let dev: FxHashSet<String> = loaded.dev.difference(&loaded.runtime).cloned().collect();
            let runtime = inherited.difference(&dev).cloned().collect();
            deps = Some(PackageDeps {
                name: loaded.name,
                runtime,
                dev,
            });
        }
        cache.insert(node.clone(), (deps.clone(), inherited.clone()));
    }
    deps
}

fn package_name(specifier: &str) -> Option<String> {
    let cleaned = specifier.trim();
    if cleaned.is_empty() || SKIP_PREFIXES.iter().any(|prefix| cleaned.starts_with(prefix)) {
        return None;
    }
    let (bare, query) = cleaned.split_once('?').unwrap_or((cleaned, ""));
    if !query.is_empty()
        && query
            .split('&')
            .any(|part| matches!(part.split('=').next().unwrap_or(""), "raw" | "url"))
    {
        return None;
    }
    if !bare.starts_with('@') {
        return Some(bare.split('/').next().unwrap_or("").to_string());
    }
    let parts: Vec<&str> = bare.splitn(3, '/').collect();
    (parts.len() > 1 && !parts[1].is_empty()).then(|| format!("{}/{}", parts[0], parts[1]))
}

fn has_local_target(base: &str, targets: impl IntoIterator<Item = String>) -> bool {
    targets.into_iter().any(|target| {
        let candidate = normpath(&join(base, &target));
        candidate_paths(&candidate).iter().any(|path| Path::new(path).is_file())
    })
}

fn matches_ts_rule(specifier: &str, rule: &TsPathRule) -> bool {
    if rule.pattern == "*" {
        return has_local_target(
            &rule.base_dir,
            rule.targets.iter().map(|target| target.replacen('*', specifier, 1)),
        );
    }
    if !rule.has_wildcard {
        return specifier == rule.pattern;
    }
    specifier.starts_with(&rule.prefix)
        && specifier.ends_with(&rule.suffix)
        && specifier.chars().count() >= rule.prefix.chars().count() + rule.suffix.chars().count()
}

fn is_ts_alias(specifier: &str, config: &TsPathConfig) -> bool {
    config.rules.iter().any(|rule| matches_ts_rule(specifier, rule))
        || config
            .base_dirs
            .iter()
            .any(|base| has_local_target(base, [specifier.to_string()]))
}

fn context_for(
    path: &str,
    relative_dir: &str,
    current: &str,
    resolver: &PathResolver,
    stats: &Option<FxHashMap<String, crate::files::paths::FileStat>>,
    chain_cache: &mut ChainCache,
) -> Option<ScriptContext> {
    if relative_dir
        .split('/')
        .any(|part| matches!(part.to_lowercase().as_str(), "scripts" | "vite-plugins") || holds_test_material(part))
    {
        return None;
    }
    let absolute = join(current, path);
    let symlink = if stats.as_ref().is_some_and(|items| items.contains_key(&absolute)) {
        Some(false)
    } else {
        None
    };
    let resolved = resolver.resolve(&absolute, symlink, None);
    let directory = dirname(&resolved).to_string();
    if directory.is_empty() {
        return None;
    }
    let deps = find_package_deps(&directory, chain_cache)?;
    let config = find_ts_config(&join(current, relative_dir));
    Some(ScriptContext { deps, config })
}

fn issue(specifier: &str, context: &ScriptContext) -> Option<(String, Severity, String)> {
    if specifier.starts_with("./") || specifier.starts_with("../") || matches!(specifier, "." | "..") {
        return None;
    }
    let package = package_name(specifier)?;
    let deps = &context.deps;
    if NODE_BUILTINS.contains(&package.as_str())
        || package == deps.name
        || deps.runtime.contains(&package)
        || context
            .config
            .as_ref()
            .is_some_and(|config| is_ts_alias(specifier, config))
    {
        return None;
    }
    if deps.dev.contains(&package) {
        Some((
            package.clone(),
            Severity::Error,
            format!("production code imports devDependency '{package}'; move it to dependencies or remove it"),
        ))
    } else {
        Some((
            package.clone(),
            Severity::Warning,
            format!("imports undeclared package '{package}' not listed in package.json"),
        ))
    }
}

fn file_findings(path: &str, text: &str, context: &ScriptContext) -> Vec<Finding> {
    let mut issues: FxHashMap<String, (Severity, String, usize)> = FxHashMap::default();
    for (specifier, line) in script_external_imports(text, true) {
        if let Some((package, severity, message)) = issue(&specifier, context) {
            issues.entry(package).or_insert((severity, message, line));
        }
    }
    issues
        .into_values()
        .map(|(severity, message, line)| Finding::code(path, line, CHECK_ID, severity, message))
        .collect()
}

/// Whether the cached specifiers name a package that the exact scan could
/// report. The cached records also cover type-only imports, so this is a
/// superset: a false answer proves the exact scan would find nothing.
fn has_reportable_candidate(checked: &CheckedOutcome, context: &ScriptContext) -> bool {
    checked
        .script_specs
        .iter()
        .any(|(specifier, _)| issue(specifier, context).is_some())
}

fn exact_findings(path: &str, context: &ScriptContext, current: &str) -> Vec<Finding> {
    let Some(text) = read_text_at(current, path) else {
        return Vec::new();
    };
    if is_generated(&text) {
        return Vec::new();
    }
    file_findings(path, &text, context)
}

pub(super) fn check_at(paths: &[String], current: &str, outcomes: Option<&FxHashMap<String, Outcome>>) -> Vec<Finding> {
    let resolver = discovery_resolver(current);
    let stats = discovered_file_stats();
    let mut chain_cache = ChainCache::default();
    let mut directories: FxHashMap<String, Option<Arc<ScriptContext>>> = FxHashMap::default();
    let mut work: Vec<(String, Arc<ScriptContext>)> = Vec::new();
    for (path, relative_dir) in eligible_paths(paths) {
        let checked = match outcomes.and_then(|outcomes| outcomes.get(&path)) {
            Some(Outcome::Checked(checked)) => Some(checked),
            _ => None,
        };
        let context = if let Some(cached) = directories.get(&relative_dir) {
            cached.clone()
        } else {
            let built = context_for(&path, &relative_dir, current, &resolver, &stats, &mut chain_cache).map(Arc::new);
            directories.insert(relative_dir.clone(), built.clone());
            built
        };
        let Some(context) = context else {
            continue;
        };
        if checked.is_some_and(|checked| !has_reportable_candidate(checked, &context)) {
            continue;
        }
        work.push((path, context));
    }
    work.par_iter()
        .flat_map_iter(|(path, context)| exact_findings(path, context, current).into_iter())
        .collect()
}
