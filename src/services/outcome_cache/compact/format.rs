use serde::{Deserialize, Serialize};

use super::super::entries::StatSignature;
use super::findings::CompactFinding;
use super::strings::StringArena;

#[derive(Serialize, Deserialize)]
pub(super) struct CompactStore<S, E> {
    pub(super) version: u32,
    pub(super) generation: [u8; 16],
    pub(super) toolchain_fingerprint: S,
    pub(super) strings: StringArena,
    pub(super) entries: Vec<E>,
}

#[derive(Serialize, Deserialize)]
pub(super) struct CompactFacts<S, F> {
    pub(super) version: u32,
    pub(super) base_generation: [u8; 16],
    pub(super) toolchain_fingerprint: S,
    pub(super) facts: Vec<(S, F)>,
}

#[derive(Serialize, Deserialize)]
pub(super) struct CompactDelta<S, E> {
    pub(super) version: u32,
    pub(super) base_generation: [u8; 16],
    pub(super) toolchain_fingerprint: S,
    pub(super) strings: StringArena,
    pub(super) upserts: Vec<E>,
    pub(super) deletes: Vec<S>,
}

#[derive(Serialize, Deserialize)]
pub(super) struct CompactEntry<S, L> {
    pub(super) path: S,
    pub(super) contract_hash: [u8; 32],
    pub(super) signature: StatSignature,
    pub(super) content_hash: [u8; 32],
    pub(super) recorded_ns: i64,
    pub(super) light: L,
}

#[derive(Serialize, Deserialize)]
pub(super) enum CompactLight<F> {
    Checked(Vec<CompactFinding>, F),
    Unsupported(u32),
    Skipped(u32),
}

pub(super) type BorrowedLightEntry<'a> = CompactEntry<&'a str, CompactLight<()>>;
