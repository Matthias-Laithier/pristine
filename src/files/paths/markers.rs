use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use rustc_hash::FxHashMap;

pub(crate) const MANIFEST_FILES: &[&str; 16] = &[
    "pristine.toml",
    "pyproject.toml",
    "package.json",
    "Cargo.toml",
    "Cargo.lock",
    "requirements.txt",
    "requirements-dev.txt",
    "setup.py",
    "setup.cfg",
    "tsconfig.json",
    "tsconfig.app.json",
    "tsconfig.base.json",
    "tsconfig.node.json",
    "jsconfig.json",
    "pnpm-workspace.yaml",
    ".env",
];

pub(crate) const GIT_MARKER_BIT: u32 = 1 << MANIFEST_FILES.len();
pub(crate) const CONTRACT_BOUNDARY_BITS: u32 = (1 << 0) | (1 << 1) | GIT_MARKER_BIT;

pub(crate) type SharedDirMarkers = Arc<Mutex<FxHashMap<PathBuf, u32>>>;

pub(crate) fn marker_bit(name: &str) -> u32 {
    match name {
        "pristine.toml" => 1 << 0,
        "pyproject.toml" => 1 << 1,
        "package.json" => 1 << 2,
        "Cargo.toml" => 1 << 3,
        "Cargo.lock" => 1 << 4,
        "requirements.txt" => 1 << 5,
        "requirements-dev.txt" => 1 << 6,
        "setup.py" => 1 << 7,
        "setup.cfg" => 1 << 8,
        "tsconfig.json" => 1 << 9,
        "tsconfig.app.json" => 1 << 10,
        "tsconfig.base.json" => 1 << 11,
        "tsconfig.node.json" => 1 << 12,
        "jsconfig.json" => 1 << 13,
        "pnpm-workspace.yaml" => 1 << 14,
        ".env" => 1 << 15,
        ".git" => GIT_MARKER_BIT,
        _ => 0,
    }
}
