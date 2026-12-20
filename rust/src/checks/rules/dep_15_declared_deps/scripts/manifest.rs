use std::borrow::Cow;
use std::path::Path;
use std::sync::{Arc, LazyLock};

use rustc_hash::{FxHashMap, FxHashSet};

use crate::imports::paths::{dirname, join, normpath};
use crate::imports::script_imports::targets::candidate_paths;
use crate::imports::script_imports::tsconfig_loader::{TsPathConfig, TsPathRule};

const NODE_BUILTIN_NAMES: &str = concat!(
    "assert async_hooks buffer child_process cluster console constants crypto dgram diagnostics_channel dns domain events fs http http2 https inspector module net os path perf_hooks ",
    "process punycode querystring readline repl stream string_decoder sys timers tls trace_events tty url util v8 vm wasi worker_threads zlib"
);
static NODE_BUILTINS: LazyLock<FxHashSet<&'static str>> = LazyLock::new(|| NODE_BUILTIN_NAMES.split(' ').collect());

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct PackageDeps {
    pub(super) name: String,
    pub(super) runtime: FxHashSet<String>,
    pub(super) dev: FxHashSet<String>,
}

#[derive(Debug, Clone)]
pub(super) struct ScriptContext {
    pub(super) deps: Arc<PackageDeps>,
    pub(super) config: Option<TsPathConfig>,
}

fn dep_keys(data: &serde_json::Map<String, serde_json::Value>, key: &str) -> FxHashSet<String> {
    data.get(key)
        .and_then(serde_json::Value::as_object)
        .map(|entry| entry.keys().cloned().collect())
        .unwrap_or_default()
}

#[derive(Clone, Default)]
pub(super) struct PackageState {
    pub(super) deps: Option<Arc<PackageDeps>>,
    inherited: Arc<FxHashSet<String>>,
}

pub(super) type PackageCache = FxHashMap<String, PackageState>;

fn apply_manifest(node: &str, base_state: PackageState) -> PackageState {
    let manifest = join(node, "package.json");
    if !Path::new(&manifest).is_file() {
        return base_state;
    }
    let Some(loaded) = load_package_json(&manifest) else {
        return base_state;
    };
    let mut next_inherited = (*base_state.inherited).clone();
    next_inherited.extend(loaded.runtime.iter().cloned());
    let dev: FxHashSet<String> = loaded.dev.difference(&loaded.runtime).cloned().collect();
    let runtime = next_inherited.difference(&dev).cloned().collect();
    PackageState {
        deps: Some(Arc::new(PackageDeps {
            name: loaded.name,
            runtime,
            dev,
        })),
        inherited: Arc::new(next_inherited),
    }
}

pub(super) fn find_package_deps_cached(directory: &str, cache: &mut PackageCache) -> Option<Arc<PackageDeps>> {
    if let Some(state) = cache.get(directory) {
        return state.deps.clone();
    }
    let mut trail = Vec::new();
    let mut current = directory.to_string();
    let mut base_state = loop {
        if let Some(state) = cache.get(&current) {
            break state.clone();
        }
        trail.push(current.clone());
        let parent = dirname(&current).to_string();
        if parent == current || Path::new(&join(&current, ".git")).exists() {
            break PackageState::default();
        }
        current = parent;
    };
    for node in trail.into_iter().rev() {
        base_state = apply_manifest(&node, base_state);
        cache.insert(node, base_state.clone());
    }
    base_state.deps
}

pub(super) fn load_package_json(path: &str) -> Option<PackageDeps> {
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

pub(super) fn contains_ignore_ascii_case(text: &str, needle: &str) -> bool {
    text.as_bytes()
        .windows(needle.len())
        .any(|window| window.eq_ignore_ascii_case(needle.as_bytes()))
}

fn has_skip_prefix(specifier: &str) -> bool {
    match specifier.as_bytes().first().copied() {
        Some(b'#' | b'/') => true,
        Some(b'n') => specifier.starts_with("node:"),
        Some(b'v') => specifier.starts_with("virtual:"),
        Some(b'b') => specifier.starts_with("bun:"),
        Some(b'h') => specifier.starts_with("http://") || specifier.starts_with("https://"),
        Some(b'd') => specifier.starts_with("data:"),
        Some(b'f') => specifier.starts_with("file:"),
        _ => false,
    }
}

fn package_name(specifier: &str) -> Option<Cow<'_, str>> {
    let cleaned = specifier.trim();
    if cleaned.is_empty() || has_skip_prefix(cleaned) {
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
        return Some(Cow::Borrowed(bare.split('/').next().unwrap_or("")));
    }
    let mut parts = bare.splitn(3, '/');
    let scope = parts.next().unwrap_or("");
    let name = parts.next().unwrap_or("");
    (!name.is_empty()).then(|| Cow::Owned(format!("{scope}/{name}")))
}

pub(super) fn external_package(specifier: &str) -> Option<Cow<'_, str>> {
    if specifier.starts_with("./") || specifier.starts_with("../") || matches!(specifier, "." | "..") {
        return None;
    }
    let package = package_name(specifier)?;
    let package_ref: &str = package.as_ref();
    (!NODE_BUILTINS.contains(package_ref)).then_some(package)
}

pub(super) fn unresolved_package<'a>(specifier: &'a str, context: &ScriptContext) -> Option<Cow<'a, str>> {
    let package = external_package(specifier)?;
    let package_ref: &str = package.as_ref();
    let deps = context.deps.as_ref();
    (package_ref != deps.name.as_str() && !deps.runtime.contains(package_ref)).then_some(package)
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

pub(super) fn is_alias(specifier: &str, context: &ScriptContext) -> bool {
    let Some(config) = context.config.as_ref() else {
        return false;
    };
    config.rules.iter().any(|rule| matches_ts_rule(specifier, rule))
        || config
            .base_dirs
            .iter()
            .any(|base| has_local_target(base, [specifier.to_string()]))
}
