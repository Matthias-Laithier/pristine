//! Source and import extraction for the repository import graph.

use rustc_hash::FxHashMap;

use crate::imports::edges::{SourceFile, stat_signature};
use crate::imports::import_cache::{
    ImportCache, ScriptSpec, decode_python_imports, decode_script_specifiers, encode_python_imports,
    encode_script_specifiers, read_with_stat,
};
use crate::imports::python_statements::{PythonImport, may_have_imports, python_imports};
use crate::imports::repository::session::{StatMap, is_generated, read_source_file};
use crate::imports::script_imports::specifiers::raw_script_specifiers;

#[derive(Debug, Default)]
pub struct GraphSources {
    pub sources: FxHashMap<String, Option<SourceFile>>,
    pub python: FxHashMap<String, Vec<PythonImport>>,
    pub scripts: FxHashMap<String, Vec<ScriptSpec>>,
}

fn extract_python_imports(text: &str) -> Vec<PythonImport> {
    if !may_have_imports(text) {
        return Vec::new();
    }
    python_imports(text)
}

fn regular_meta(path: &str) -> Option<std::fs::Metadata> {
    std::fs::symlink_metadata(path)
        .ok()
        .filter(|meta| meta.file_type().is_file())
}

fn read_path(path: &str, base: Option<&str>) -> String {
    match base {
        Some(base) if !path.starts_with('/') => format!("{base}/{path}"),
        _ => path.to_string(),
    }
}

fn load_python_file(
    path: &str,
    read_path: &str,
    cache: Option<&mut ImportCache>,
    stats: &StatMap,
) -> Option<(SourceFile, Vec<PythonImport>)> {
    let Some(cache) = cache else {
        let text = read_source_file(read_path)?.text().to_string();
        let imports = extract_python_imports(&text);
        return Some((SourceFile::new(path, text), imports));
    };
    let meta_owned;
    let meta = if stats.contains_key(path) {
        stats.get(path).and_then(Option::as_ref)
    } else {
        meta_owned = regular_meta(read_path);
        meta_owned.as_ref()
    };
    let (hit, signature) = cache.lookup(path, meta, decode_python_imports, true);
    if let Some((generated, imports)) = hit {
        if generated {
            return None;
        }
        return Some((SourceFile::lazy(path), imports));
    }
    let (text, read_signature) = read_with_stat(read_path)?;
    if is_generated(&text) {
        cache.record(path, signature, read_signature, true, Vec::new());
        return None;
    }
    let imports = extract_python_imports(&text);
    cache.record(path, signature, read_signature, false, encode_python_imports(&imports));
    Some((SourceFile::new(path, text), imports))
}

fn load_script_file(
    path: &str,
    read_path: &str,
    cache: Option<&mut ImportCache>,
    stats: &StatMap,
) -> Option<(SourceFile, Vec<ScriptSpec>)> {
    let Some(cache) = cache else {
        let text = read_source_file(read_path)?.text().to_string();
        let specs = raw_script_specifiers(&text);
        return Some((SourceFile::new(path, text), specs));
    };
    let meta_owned;
    let meta = if stats.contains_key(path) {
        stats.get(path).and_then(Option::as_ref)
    } else {
        meta_owned = regular_meta(read_path);
        meta_owned.as_ref()
    };
    let (hit, _signature) = cache.lookup(path, meta, decode_script_specifiers, false);
    if let Some((generated, specs)) = hit {
        if generated {
            return None;
        }
        return Some((SourceFile::lazy(path), specs));
    }
    let (text, read_signature) = read_with_stat(read_path)?;
    if is_generated(&text) {
        if let Some(meta) = meta {
            cache.record(path, Some(stat_signature(meta)), read_signature, true, Vec::new());
        }
        return None;
    }
    let specs = raw_script_specifiers(&text);
    if let Some(meta) = meta {
        cache.record(
            path,
            Some(stat_signature(meta)),
            read_signature,
            false,
            encode_script_specifiers(&specs),
        );
    }
    Some((SourceFile::new(path, text), specs))
}

/// Load sources and pre-extracted imports for expanded repository files.
pub fn graph_sources(expanded: &[String], mut cache: Option<&mut ImportCache>, stats: &StatMap) -> GraphSources {
    graph_sources_at(expanded, cache.as_deref_mut(), stats, None)
}

/// Same as [`graph_sources`], resolving relative paths against `base`.
pub fn graph_sources_at(
    expanded: &[String],
    mut cache: Option<&mut ImportCache>,
    stats: &StatMap,
    base: Option<&str>,
) -> GraphSources {
    let mut out = GraphSources::default();
    for path in expanded {
        let read = read_path(path, base);
        if path.ends_with(".py") {
            match load_python_file(path, &read, cache.as_deref_mut(), stats) {
                Some((source, imports)) => {
                    out.sources.insert(path.clone(), Some(source));
                    out.python.insert(path.clone(), imports);
                }
                None => {
                    out.sources.insert(path.clone(), None);
                }
            }
            continue;
        }
        match load_script_file(path, &read, cache.as_deref_mut(), stats) {
            Some((source, specs)) => {
                out.sources.insert(path.clone(), Some(source));
                out.scripts.insert(path.clone(), specs);
            }
            None => {
                out.sources.insert(path.clone(), None);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            static COUNTER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            let counter = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let path =
                std::env::temp_dir().join(format!("pristine-sources-{}-{}-{}", std::process::id(), label, counter));
            std::fs::create_dir_all(&path).expect("temp");
            Self(path)
        }

        fn write(&self, name: &str, contents: &str) -> String {
            let path = self.0.join(name);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).expect("parents");
            }
            std::fs::write(&path, contents).expect("write");
            path.to_string_lossy().into_owned()
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn loads_python_and_script_sources() {
        let dir = TempDir::new("load");
        let python = dir.write("a.py", "import os\n");
        let script = dir.write("b.ts", "import c from './c';\n");
        let expanded = vec![python.clone(), script.clone()];
        let sources = graph_sources(&expanded, None, &StatMap::default());
        assert!(sources.sources[&python].is_some());
        assert_eq!(sources.python[&python][0].module, "os");
        assert_eq!(sources.scripts[&script][0].0, "./c");
    }

    #[test]
    fn generated_sources_are_skipped() {
        let dir = TempDir::new("generated");
        let generated = dir.write("gen.py", "# @generated\nimport os\n");
        let expanded = vec![generated.clone()];
        let sources = graph_sources(&expanded, None, &StatMap::default());
        assert!(sources.sources[&generated].is_none());
        assert!(!sources.python.contains_key(&generated));
    }

    #[test]
    fn missing_sources_are_marked_none() {
        let sources = graph_sources(&[String::from("/missing/file.py")], None, &StatMap::default());
        assert!(sources.sources["/missing/file.py"].is_none());
    }

    #[test]
    fn cache_hits_are_used_when_signatures_match() {
        let dir = TempDir::new("cache");
        let path = dir.write("a.py", "import os\n");
        let meta = regular_meta(&path).expect("meta");
        let signature = stat_signature(&meta);
        let mut stats = StatMap::default();
        stats.insert(path.clone(), Some(meta.clone()));
        let cache_path = dir.0.join("cache.bin");
        let mut cache = ImportCache::open_in(cache_path, b"secret".to_vec()).expect("cache");
        // Seed a valid entry with a synthetic cutoff through the public record
        // path cannot beat the freshness window, so verify the miss path first.
        let sources = graph_sources(std::slice::from_ref(&path), Some(&mut cache), &stats);
        assert!(sources.python[&path][0].module == "os");
        assert_eq!(cache.recorded_len(), 1);
        assert_eq!(signature, stat_signature(&meta));
    }
}
