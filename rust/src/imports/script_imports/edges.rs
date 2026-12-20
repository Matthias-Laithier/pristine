use std::borrow::Cow;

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
}

impl DirState {
    fn new(directory: &str) -> Self {
        let prefix = if !directory.is_empty() && !directory.ends_with('/') {
            format!("{directory}/")
        } else {
            directory.to_string()
        };
        Self {
            directory: directory.to_string(),
            prefix,
        }
    }
}

fn file_target(state: &DirState, resolver: &mut EdgeResolver, specifier: &str) -> Option<String> {
    if is_relative_specifier(specifier) {
        return resolver.relative_lookup(&state.directory, &state.prefix, specifier);
    }
    resolver.resolve_alias(&state.directory, specifier)
}

fn append_file_edges(
    path: &str,
    specifiers: &[(String, usize)],
    state: &DirState,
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

fn state_for<'a>(state: &'a mut Option<DirState>, directory: &str) -> &'a DirState {
    let current = state.get_or_insert_with(|| DirState::new(directory));
    if current.directory != directory {
        *current = DirState::new(directory);
    }
    current
}

fn specs_for_file<'a>(
    file: &SourceFile,
    pre_extracted: Option<&'a FxHashMap<String, Vec<(String, usize)>>>,
) -> Cow<'a, [(String, usize)]> {
    match pre_extracted.and_then(|extracted| extracted.get(&file.path)) {
        Some(found) => Cow::Borrowed(found.as_slice()),
        None => Cow::Owned(raw_script_specifiers(file.text())),
    }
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
        let specs = specs_for_file(file, pre_extracted);
        if specs.is_empty() {
            continue;
        }
        let state = state_for(&mut state, dirname(&file.path));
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

pub(crate) struct EdgeResolver {
    target_index: FxHashMap<String, String>,
    current: String,
    pub(crate) lookup: TsConfigLookup,
    alias_resolvers: FxHashMap<String, Option<AliasResolver>>,
    relative: FxHashMap<String, AliasCache>,
}

impl EdgeResolver {
    pub(crate) fn new(known_paths: &FxHashSet<String>, current: &str, lookup: TsConfigLookup) -> Self {
        Self {
            target_index: build_target_index(known_paths),
            current: current.to_string(),
            lookup,
            alias_resolvers: FxHashMap::default(),
            relative: FxHashMap::default(),
        }
    }

    pub(crate) fn resolve_file(&mut self, path: &str, specs: &[(String, usize)]) -> Vec<ImportEdge> {
        let mut edges = Vec::new();
        if !specs.is_empty() {
            append_file_edges(path, specs, &DirState::new(dirname(path)), self, &mut edges);
        }
        edges
    }

    pub(super) fn relative_lookup(&mut self, directory: &str, prefix: &str, specifier: &str) -> Option<String> {
        if let Some(cache) = self.relative.get_mut(directory) {
            if let Some(value) = cache.get(specifier) {
                return value.clone();
            }
            let target = normpath(&format!("{prefix}{specifier}"));
            let resolved = self.target_index.get(&target).cloned();
            cache.insert(specifier.to_string(), resolved.clone());
            return resolved;
        }
        let target = normpath(&format!("{prefix}{specifier}"));
        let resolved = self.target_index.get(&target).cloned();
        let mut cache = AliasCache::default();
        cache.insert(specifier.to_string(), resolved.clone());
        self.relative.insert(directory.to_string(), cache);
        resolved
    }

    pub(super) fn resolve_alias(&mut self, directory: &str, specifier: &str) -> Option<String> {
        if !self.alias_resolvers.contains_key(directory) {
            let config = self.lookup.find(directory, Some(&self.current));
            let entry = config.map(|config| (config, AliasCache::default()));
            self.alias_resolvers.insert(directory.to_string(), entry);
        }
        let (config, cache) = self.alias_resolvers.get_mut(directory)?.as_mut()?;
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
