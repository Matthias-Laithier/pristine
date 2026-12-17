//! Script import edge resolution using relative paths, discovered index files,
//! and `tsconfig` path aliases.

use rustc_hash::{FxHashMap, FxHashSet};

use crate::imports::edges::{ImportEdge, SourceFile, cwd_realpath};
use crate::imports::paths::{dirname, normpath};
use crate::imports::script_imports::specifiers::{is_relative_specifier, raw_script_specifiers};
use crate::imports::script_imports::targets::{build_target_index, candidate_paths, fast_norm};
use crate::imports::script_imports::tsconfig::{TsConfigLookup, alias_targets};
use crate::imports::script_imports::tsconfig_loader::TsPathConfig;

type AliasCache = FxHashMap<String, Option<String>>;
type AliasResolver = (TsPathConfig, AliasCache);

/// Resolve one specifier against a set of known files.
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
    for target in targets {
        for candidate in candidate_paths(&target) {
            if known_paths.contains(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

struct EdgeResolver {
    target_index: FxHashMap<String, String>,
    current: String,
    lookup: TsConfigLookup,
    alias_resolvers: FxHashMap<String, Option<AliasResolver>>,
    relative: FxHashMap<String, AliasCache>,
}

impl EdgeResolver {
    fn new(known_paths: &FxHashSet<String>, current: &str, lookup: TsConfigLookup) -> Self {
        Self {
            target_index: build_target_index(known_paths),
            current: current.to_string(),
            lookup,
            alias_resolvers: FxHashMap::default(),
            relative: FxHashMap::default(),
        }
    }

    fn aliases_in(&mut self, directory: &str) -> Option<AliasResolver> {
        if let Some(entry) = self.alias_resolvers.get(directory) {
            return entry.clone();
        }
        let config = self.lookup.find(directory, Some(&self.current));
        let entry = config.map(|config| (config, AliasCache::default()));
        self.alias_resolvers.insert(directory.to_string(), entry.clone());
        entry
    }

    fn relative_lookup(&mut self, directory: &str, prefix: &str, specifier: &str) -> Option<String> {
        let cache = self.relative.entry(directory.to_string()).or_default();
        if let Some(value) = cache.get(specifier) {
            return value.clone();
        }
        let target = normpath(&format!("{prefix}{specifier}"));
        let resolved = self.target_index.get(&target).cloned();
        cache.insert(specifier.to_string(), resolved.clone());
        resolved
    }

    fn resolve_alias(&mut self, directory: &str, specifier: &str) -> Option<String> {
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

struct DirState {
    directory: String,
    prefix: String,
    aliases: Option<AliasResolver>,
    aliases_loaded: bool,
}

fn append_file_edges(
    path: &str,
    specifiers: &[(String, usize)],
    state: &mut DirState,
    resolver: &mut EdgeResolver,
    edges: &mut Vec<ImportEdge>,
) {
    for (specifier, line) in specifiers {
        let target = if is_relative_specifier(specifier) {
            resolver.relative_lookup(&state.directory, &state.prefix, specifier)
        } else {
            if !state.aliases_loaded {
                state.aliases = resolver.aliases_in(&state.directory);
                state.aliases_loaded = true;
            }
            match &state.aliases {
                None => continue,
                Some((_, cache)) => match cache.get(specifier) {
                    Some(target) => target.clone(),
                    None => resolver.resolve_alias(&state.directory, specifier),
                },
            }
        };
        if let Some(target) = target {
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

/// Resolve with an explicit repository root (used by tests and by sessions that
/// run against a different working directory).
pub fn read_script_edges_with_current(
    files: &[SourceFile],
    pre_extracted: Option<&FxHashMap<String, Vec<(String, usize)>>>,
    current: Option<&str>,
) -> Vec<ImportEdge> {
    read_script_edges_with_lookup(files, pre_extracted, current, TsConfigLookup::default())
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
    let mut state: Option<DirState> = None;
    for file in files {
        let path = file.path.as_str();
        let specs = pre_extracted
            .and_then(|extracted| extracted.get(path))
            .cloned()
            .unwrap_or_else(|| raw_script_specifiers(file.text()));
        if specs.is_empty() {
            continue;
        }
        let directory = match path.rfind('/') {
            Some(0) => String::from("/"),
            Some(slash) => path[..slash].to_string(),
            None => String::new(),
        };
        let needs_new_state = state.as_ref().is_none_or(|state| state.directory != directory);
        if needs_new_state {
            let prefix = if !directory.is_empty() && !directory.ends_with('/') {
                format!("{directory}/")
            } else {
                directory.clone()
            };
            state = Some(DirState {
                directory,
                prefix,
                aliases: None,
                aliases_loaded: false,
            });
        }
        if let Some(state) = state.as_mut() {
            append_file_edges(path, &specs, state, &mut resolver, &mut edges);
        }
    }
    edges
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sources(pairs: &[(&str, &str)]) -> Vec<SourceFile> {
        pairs.iter().map(|(path, text)| SourceFile::new(*path, *text)).collect()
    }

    #[test]
    fn resolves_relative_and_index_imports() {
        let files = sources(&[
            ("src/app.ts", "import './util';\nimport './pkg';\n"),
            ("src/util.ts", "export const u = 1;\n"),
            ("src/pkg/index.ts", "export const p = 1;\n"),
        ]);
        let edges = read_script_edges(&files, None);
        assert_eq!(
            edges
                .iter()
                .map(|edge| (edge.source.as_str(), edge.target.as_str()))
                .collect::<Vec<_>>(),
            vec![("src/app.ts", "src/util.ts"), ("src/app.ts", "src/pkg/index.ts")]
        );
    }

    #[test]
    fn resolves_compiled_suffixes_back_to_sources() {
        let files = sources(&[
            ("src/app.js", "require('./legacy');\n"),
            ("src/legacy.ts", "export const x = 1;\n"),
        ]);
        let edges = read_script_edges(&files, None);
        assert_eq!(edges, vec![ImportEdge::new("src/app.js", "src/legacy.ts", 1)]);
    }

    #[test]
    fn ignores_unresolved_and_skips_non_relative_without_aliases() {
        let files = sources(&[("src/app.ts", "import 'react';\nimport './missing';\n")]);
        assert!(read_script_edges(&files, None).is_empty());
    }

    #[test]
    fn resolves_tsconfig_aliases_from_explicit_current() {
        let root = std::env::temp_dir().join(format!(
            "pristine-script-edges-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(root.join("src/special")).expect("dirs");
        std::fs::write(
            root.join("tsconfig.json"),
            r#"{"compilerOptions": {"paths": {"@/*": ["src/*"], "@/ui/*": ["src/design/*"], "@/ui/btn": ["src/special/button"]}}}"#,
        )
        .expect("config");
        let root_str = std::fs::canonicalize(&root)
            .unwrap_or_else(|_| root.clone())
            .to_string_lossy()
            .into_owned();
        let files = sources(&[
            (
                "src/app.ts",
                "import b from \"@/ui/btn\";\nimport c from \"@/ui/card\";\n",
            ),
            ("src/special/button.ts", "export default 1;\n"),
            ("src/design/card.ts", "export const card = 1;\n"),
        ]);
        let edges = read_script_edges_with_current(&files, None, Some(&root_str));
        assert_eq!(
            edges
                .iter()
                .map(|edge| (edge.source.as_str(), edge.target.as_str()))
                .collect::<Vec<_>>(),
            vec![
                ("src/app.ts", "src/special/button.ts"),
                ("src/app.ts", "src/design/card.ts"),
            ]
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn resolve_specifier_prefers_exact_files_then_suffixes() {
        let known: FxHashSet<String> = ["src/a.ts", "src/a/index.tsx"]
            .iter()
            .map(|path| path.to_string())
            .collect();
        assert_eq!(
            resolve_specifier("src/main.ts", "./a", &known, None, None).as_deref(),
            Some("src/a.ts")
        );
        assert_eq!(
            resolve_specifier("src/main.ts", "./a/index", &known, None, None).as_deref(),
            Some("src/a/index.tsx")
        );
    }

    #[test]
    fn pre_extracted_specifiers_are_used_verbatim() {
        let files = sources(&[
            ("src/app.ts", "const nothing = 1;\n"),
            ("src/util.ts", "export const u = 1;\n"),
        ]);
        let mut pre_extracted = FxHashMap::default();
        pre_extracted.insert("src/app.ts".to_string(), vec![("./util".to_string(), 4)]);
        let edges = read_script_edges(&files, Some(&pre_extracted));
        assert_eq!(edges, vec![ImportEdge::new("src/app.ts", "src/util.ts", 4)]);
    }
}
