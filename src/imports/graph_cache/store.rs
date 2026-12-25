use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::imports::edges::{FileSignature, stat_signature};
use crate::services::cache_files::{acquire_store_lock, atomic_write, compress_lz4, decompress_lz4, ensure_gitignore};
use bincode::Options;

use super::probes::PROBE_LIMIT;
use super::types::{EDGE_LIMIT, ENTRY_LIMIT, GraphEdgeStore, STORE_LIMIT_IN_BYTES, STORE_VERSION};

const UNCOMPRESSED_STORE_LIMIT_IN_BYTES: u64 = 512 * 1024 * 1024;

fn within_limits(store: &GraphEdgeStore) -> bool {
    let python_ok = store.python.as_ref().is_none_or(|py| {
        py.files.len() <= ENTRY_LIMIT && py.files.iter().map(|f| f.edges.len()).sum::<usize>() <= EDGE_LIMIT
    });
    let scripts_ok = store.scripts.as_ref().is_none_or(|sc| {
        sc.files.len() <= ENTRY_LIMIT
            && sc.probes.total_len() <= PROBE_LIMIT
            && sc.files.iter().map(|f| f.edges.len()).sum::<usize>() <= EDGE_LIMIT
    });
    let rust_ok = store.rust.as_ref().is_none_or(|rs| {
        rs.files.len() <= ENTRY_LIMIT
            && rs.cargo_probes.len() <= PROBE_LIMIT
            && rs
                .files
                .iter()
                .map(|f| f.use_edges.len() + f.mod_edges.len())
                .sum::<usize>()
                <= EDGE_LIMIT
    });
    python_ok && scripts_ok && rust_ok
}

pub(super) fn partitioned_store_path(
    cache_directory: &Path,
    canonical_base: &str,
    canonical_cwd: &str,
    canonical_root: &Path,
) -> PathBuf {
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"pristine-graph-edge-cache-partition-v1\0");
    hasher.update(canonical_base.as_bytes());
    hasher.update(b"\0");
    hasher.update(canonical_cwd.as_bytes());
    hasher.update(b"\0");
    hasher.update(canonical_root.to_string_lossy().as_bytes());
    let hex = hasher.finalize().to_hex();
    cache_directory.join(format!("graph-edges-{}.bin", &hex[..16]))
}

fn codec() -> impl Options {
    bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .reject_trailing_bytes()
        .with_limit(UNCOMPRESSED_STORE_LIMIT_IN_BYTES)
}

fn current_file_signature(path: &Path) -> Option<FileSignature> {
    fs::symlink_metadata(path)
        .ok()
        .filter(|meta| meta.file_type().is_file())
        .map(|meta| stat_signature(&meta))
}

fn read_regular_bytes_with_sig(path: &Path) -> Option<(Vec<u8>, FileSignature)> {
    let link_meta = fs::symlink_metadata(path).ok()?;
    if !link_meta.file_type().is_file() || link_meta.len() > STORE_LIMIT_IN_BYTES {
        return None;
    }
    let file = fs::File::open(path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > STORE_LIMIT_IN_BYTES {
        return None;
    }
    let signature = stat_signature(&meta);
    let capacity = usize::try_from(meta.len()).ok()?;
    let mut payload = Vec::with_capacity(capacity);
    file.take(STORE_LIMIT_IN_BYTES + 1).read_to_end(&mut payload).ok()?;
    (payload.len() as u64 <= STORE_LIMIT_IN_BYTES).then_some((payload, signature))
}

pub(super) fn read_store_with_sig(
    path: &Path,
    expected_fingerprint: &str,
    expected_base: &str,
    expected_cwd: &str,
) -> Option<(GraphEdgeStore, FileSignature)> {
    let (payload, signature) = read_regular_bytes_with_sig(path)?;
    let raw = decompress_lz4(&payload, UNCOMPRESSED_STORE_LIMIT_IN_BYTES)?;
    let store: GraphEdgeStore = codec().deserialize(&raw).ok()?;
    let valid = store.version == STORE_VERSION
        && store.toolchain_fingerprint == expected_fingerprint
        && store.base == expected_base
        && store.cwd == expected_cwd
        && within_limits(&store);
    valid.then_some((store, signature))
}

pub(super) fn read_store(
    path: &Path,
    expected_fingerprint: &str,
    expected_base: &str,
    expected_cwd: &str,
) -> Option<GraphEdgeStore> {
    read_store_with_sig(path, expected_fingerprint, expected_base, expected_cwd).map(|(store, _)| store)
}

pub(super) struct DirtySlots {
    pub python: bool,
    pub scripts: bool,
    pub rust: bool,
}

impl DirtySlots {
    pub(super) fn any(&self) -> bool {
        self.python || self.scripts || self.rust
    }
}

fn merge_dirty_slots(disk: Option<GraphEdgeStore>, current: &GraphEdgeStore, dirty: &DirtySlots) -> GraphEdgeStore {
    let mut merged = disk.unwrap_or_else(|| {
        GraphEdgeStore::empty(
            current.toolchain_fingerprint.clone(),
            current.base.clone(),
            current.cwd.clone(),
        )
    });
    if dirty.python {
        merged.python = current.python.clone();
    }
    if dirty.scripts {
        merged.scripts = current.scripts.clone();
    }
    if dirty.rust {
        merged.rust = current.rust.clone();
    }
    merged
}

fn serialize_store(store: &GraphEdgeStore) -> std::io::Result<Vec<u8>> {
    let raw = codec()
        .serialize(store)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
    let payload = compress_lz4(&raw);
    if payload.len() as u64 > STORE_LIMIT_IN_BYTES {
        return Err(std::io::Error::other("graph cache write skipped"));
    }
    Ok(payload)
}

pub(super) fn write_store(
    cache_directory: &Path,
    store_path: &Path,
    store: &GraphEdgeStore,
    dirty: &DirtySlots,
    opened_sig: &mut Option<FileSignature>,
) -> std::io::Result<()> {
    if !dirty.any() || !within_limits(store) {
        return Err(std::io::Error::other("graph cache write skipped"));
    }
    fs::create_dir_all(cache_directory)?;
    ensure_gitignore(cache_directory)?;
    let Some(_lock) = acquire_store_lock(store_path) else {
        return Err(std::io::Error::other("graph cache write skipped"));
    };
    let payload = if current_file_signature(store_path) == *opened_sig {
        serialize_store(store)?
    } else {
        let disk = read_store(store_path, &store.toolchain_fingerprint, &store.base, &store.cwd);
        let merged = merge_dirty_slots(disk, store, dirty);
        if !within_limits(&merged) {
            return Err(std::io::Error::other("graph cache write skipped"));
        }
        serialize_store(&merged)?
    };
    atomic_write(store_path, &payload)?;
    *opened_sig = current_file_signature(store_path);
    Ok(())
}
