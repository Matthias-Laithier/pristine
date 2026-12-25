use serde::{Deserialize, Serialize};

use super::probes::{CargoProbe, ScriptResolutionProbes};
use crate::imports::edges::ImportEdge;

pub const STORE_VERSION: u32 = 3;
pub const STORE_LIMIT_IN_BYTES: u64 = 128 * 1024 * 1024;
pub const ENTRY_LIMIT: usize = 200_000;
pub const EDGE_LIMIT: usize = 2_000_000;

#[cfg(test)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ResolutionMode {
    #[default]
    Empty,
    FullHit,
    Incremental,
    Fallback,
}

#[cfg(test)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LanguageResolutionStats {
    pub mode: ResolutionMode,
    pub reused_peers: usize,
    pub resolved_files: usize,
}

#[cfg(test)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ResolutionStats {
    pub python: LanguageResolutionStats,
    pub scripts: LanguageResolutionStats,
    pub rust: LanguageResolutionStats,
    pub saved: bool,
}

pub(super) struct LangOutcome<E, C> {
    pub edges: E,
    pub cache: Option<C>,
    pub dirty: bool,
    #[cfg(test)]
    pub stats: LanguageResolutionStats,
}

impl<E, C> LangOutcome<E, C> {
    pub(super) fn empty(edges: E, cache: Option<C>) -> Self {
        Self {
            edges,
            cache,
            dirty: false,
            #[cfg(test)]
            stats: LanguageResolutionStats::default(),
        }
    }

    pub(super) fn full_hit(edges: E, cache: C, #[allow(unused_variables)] reused_peers: usize) -> Self {
        Self {
            edges,
            cache: Some(cache),
            dirty: false,
            #[cfg(test)]
            stats: LanguageResolutionStats {
                mode: ResolutionMode::FullHit,
                reused_peers,
                resolved_files: 0,
            },
        }
    }

    pub(super) fn fallback(
        edges: E,
        cache: Option<C>,
        dirty: bool,
        #[allow(unused_variables)] resolved_files: usize,
    ) -> Self {
        Self {
            edges,
            cache,
            dirty,
            #[cfg(test)]
            stats: LanguageResolutionStats {
                mode: ResolutionMode::Fallback,
                reused_peers: 0,
                resolved_files,
            },
        }
    }
}

pub(super) struct RustEdges {
    pub use_edges: Vec<ImportEdge>,
    pub mod_edges: Vec<ImportEdge>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(super) struct CachedEdge {
    pub target: String,
    pub line: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct CachedFileEdges {
    pub path: String,
    pub input_digest: [u8; 32],
    pub edges: Vec<CachedEdge>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct CachedRustFileEdges {
    pub path: String,
    pub input_digest: [u8; 32],
    pub use_edges: Vec<CachedEdge>,
    pub mod_edges: Vec<CachedEdge>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct PythonEdgeCache {
    pub paths_digest: [u8; 32],
    pub modules_digest: [u8; 32],
    pub files: Vec<CachedFileEdges>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct ScriptEdgeCache {
    pub paths_digest: [u8; 32],
    pub probes: ScriptResolutionProbes,
    pub files: Vec<CachedFileEdges>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct RustEdgeCache {
    pub paths_digest: [u8; 32],
    pub cargo_probes: Vec<CargoProbe>,
    pub files: Vec<CachedRustFileEdges>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct GraphEdgeStore {
    pub version: u32,
    pub toolchain_fingerprint: String,
    pub base: String,
    pub cwd: String,
    pub python: Option<PythonEdgeCache>,
    pub scripts: Option<ScriptEdgeCache>,
    pub rust: Option<RustEdgeCache>,
}

impl GraphEdgeStore {
    pub(super) fn empty(toolchain_fingerprint: String, base: String, cwd: String) -> Self {
        Self {
            version: STORE_VERSION,
            toolchain_fingerprint,
            base,
            cwd,
            python: None,
            scripts: None,
            rust: None,
        }
    }
}

pub(super) fn paths_digest(sorted_paths: &[String]) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new();
    hasher.update(&(sorted_paths.len() as u64).to_le_bytes());
    for path in sorted_paths {
        hasher.update(&(path.len() as u64).to_le_bytes());
        hasher.update(path.as_bytes());
        hasher.update(b"\0");
    }
    hasher.finalize().into()
}

pub(super) fn to_cached_edges(edges: Vec<ImportEdge>) -> Vec<CachedEdge> {
    edges
        .into_iter()
        .map(|edge| CachedEdge {
            target: edge.target,
            line: edge.line,
        })
        .collect()
}

pub(super) fn flatten_edges(files: &[CachedFileEdges]) -> Vec<ImportEdge> {
    let total: usize = files.iter().map(|entry| entry.edges.len()).sum();
    let mut edges = Vec::with_capacity(total);
    for entry in files {
        for edge in &entry.edges {
            edges.push(ImportEdge::new(entry.path.as_str(), edge.target.as_str(), edge.line));
        }
    }
    edges
}
