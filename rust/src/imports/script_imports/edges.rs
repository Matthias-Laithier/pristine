use rustc_hash::{FxHashMap, FxHashSet};

use crate::imports::edges::{ImportEdge, SourceFile, cwd_realpath};
use crate::imports::paths::{dirname, normpath};
use crate::imports::script_imports::specifiers::{is_relative_specifier, raw_script_specifiers};
use crate::imports::script_imports::targets::{build_target_index, candidate_paths, fast_norm};
use crate::imports::script_imports::tsconfig::{TsConfigLookup, alias_targets};
use crate::imports::script_imports::tsconfig_loader::TsPathConfig;

struct DirState {
    directory: String,
    prefix: String,
    aliases: Option<Option<AliasResolver>>,
}

impl DirState {
    fn new(directory: String) -> Self {
        let prefix = if !directory.is_empty() && !directory.ends_with('/') {
            format!("{directory}/")
        } else {
            directory.clone()
        };
        Self {
            directory,
            prefix,
            aliases: None,
        }
    }
}

fn alias_target(state: &mut DirState, resolver: &mut EdgeResolver, specifier: &str) -> Option<String> {
    let aliases = state
        .aliases
        .get_or_insert_with(|| resolver.aliases_in(&state.directory));
    if let Some(target) = aliases.as_ref()?.1.get(specifier) {
        return target.clone();
    }
    resolver.resolve_alias(&state.directory, specifier)
}

fn file_target(state: &mut DirState, resolver: &mut EdgeResolver, specifier: &str) -> Option<String> {
    if is_relative_specifier(specifier) {
        return resolver.relative_lookup(&state.directory, &state.prefix, specifier);
    }
    alias_target(state, resolver, specifier)
}

fn append_file_edges(
    path: &str,
    specifiers: &[(String, usize)],
    state: &mut DirState,
    resolver: &mut EdgeResolver,
    edges: &mut Vec<ImportEdge>,
) {
    for (specifier, line) in specifiers {
        if let Some(target) = file_target(state, resolver, specifier) {
            edges.push(ImportEdge::new(path, target, *line));
        }
    }
}

pub fn read_script_edges(
    files: &[SourceFile],
    pre_extracted: Option<&FxHashMap<String, Vec<(String, usize)>>>,
) -> Vec<ImportEdge> {
    read_script_edges_with_current(files, pre_extracted, None)
}

pub fn read_script_edges_with_current(
    files: &[SourceFile],
    pre_extracted: Option<&FxHashMap<String, Vec<(String, usize)>>>,
    current: Option<&str>,
) -> Vec<ImportEdge> {
    read_script_edges_with_lookup(files, pre_extracted, current, TsConfigLookup::default())
}

fn state_for(state: &mut Option<DirState>, directory: String) -> &mut DirState {
    let state = state.get_or_insert_with(|| DirState::new(directory.clone()));
    if state.directory != directory {
        *state = DirState::new(directory);
    }
    state
}

pub fn read_script_edges_with_lookup(
    files: &[SourceFile],
    pre_extracted: Option<&FxHashMap<String, Vec<(String, usize)>>>,
    current: Option<&str>,
    lookup: TsConfigLookup,
) -> Vec<ImportEdge> {
    let known_paths: FxHashSet<String> = files.iter().map(|file| file.path.clone()).collect();
    let current = current.map(str::to_string).unwrap_or_else(cwd_realpath);
    let mut resolver = EdgeResolver::new(&known_paths, &current, lookup);
    let mut edges = Vec::new();
    let mut state = None;
    for file in files {
        let specs = pre_extracted
            .and_then(|extracted| extracted.get(&file.path))
            .cloned()
            .unwrap_or_else(|| raw_script_specifiers(file.text()));
        if specs.is_empty() {
            continue;
        }
        let state = state_for(&mut state, dirname(&file.path).to_string());
        append_file_edges(&file.path, &specs, state, &mut resolver, &mut edges);
    }
    edges
}

pub(super) type AliasCache = FxHashMap<String, Option<String>>;
pub(super) type AliasResolver = (TsPathConfig, AliasCache);

pub fn resolve_specifier(
    importer: &str,
    specifier: &str,
    known_paths: &FxHashSet<String>,
    config: Option<&TsPathConfig>,
    current: Option<&str>,
) -> Option<String> {
    let directory = dirname(importer);
    let targets: Vec<String> = if is_relative_specifier(specifier) {
        vec![fast_norm(directory, specifier)]
    } else {
        config
            .map(|config| alias_targets(specifier, config, current))
            .unwrap_or_default()
    };
    targets
        .into_iter()
        .find_map(|target| known_candidate(&target, known_paths))
}

fn known_candidate(target: &str, known_paths: &FxHashSet<String>) -> Option<String> {
    candidate_paths(target)
        .into_iter()
        .find(|candidate| known_paths.contains(candidate))
}

pub(super) struct EdgeResolver {
    target_index: FxHashMap<String, String>,
    current: String,
    lookup: TsConfigLookup,
    alias_resolvers: FxHashMap<String, Option<AliasResolver>>,
    relative: FxHashMap<String, AliasCache>,
}

impl EdgeResolver {
    pub(super) fn new(known_paths: &FxHashSet<String>, current: &str, lookup: TsConfigLookup) -> Self {
        Self {
            target_index: build_target_index(known_paths),
            current: current.to_string(),
            lookup,
            alias_resolvers: FxHashMap::default(),
            relative: FxHashMap::default(),
        }
    }

    pub(super) fn aliases_in(&mut self, directory: &str) -> Option<AliasResolver> {
        if let Some(entry) = self.alias_resolvers.get(directory) {
            return entry.clone();
        }
        let config = self.lookup.find(directory, Some(&self.current));
        let entry = config.map(|config| (config, AliasCache::default()));
        self.alias_resolvers.insert(directory.to_string(), entry.clone());
        entry
    }

    pub(super) fn relative_lookup(&mut self, directory: &str, prefix: &str, specifier: &str) -> Option<String> {
        let cache = self.relative.entry(directory.to_string()).or_default();
        if let Some(value) = cache.get(specifier) {
            return value.clone();
        }
        let target = normpath(&format!("{prefix}{specifier}"));
        let resolved = self.target_index.get(&target).cloned();
        cache.insert(specifier.to_string(), resolved.clone());
        resolved
    }

    pub(super) fn resolve_alias(&mut self, directory: &str, specifier: &str) -> Option<String> {
        let entry = self.alias_resolvers.get_mut(directory)?;
        let (config, cache) = entry.as_mut()?;
        if let Some(value) = cache.get(specifier) {
            return value.clone();
        }
        let target = alias_targets(specifier, config, Some(&self.current))
            .into_iter()
            .find_map(|item| self.target_index.get(&item).cloned());
        cache.insert(specifier.to_string(), target.clone());
        target
    }
}
