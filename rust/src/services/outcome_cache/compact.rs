use std::path::Path;

use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};

use crate::reports::findings::{Finding, FindingKind, Severity};

use super::entries::{CacheEntry, CacheKey, LightOutcome, StatSignature};
use super::store::{ENTRY_LIMIT, STORE_NAME, STORE_VERSION, StringArena, StringInterner, read_store, write_store};

const WARNING_FLAG: u8 = 1;
const VERIFICATION_FLAG: u8 = 2;

#[derive(Serialize, Deserialize)]
struct CompactStore {
    version: u32,
    toolchain_fingerprint: String,
    strings: StringArena,
    entries: Vec<CompactEntry>,
}

#[derive(Serialize, Deserialize)]
struct CompactEntry {
    path: String,
    contract_hash: [u8; 32],
    signature: StatSignature,
    content_hash: [u8; 32],
    light: CompactLight,
}

#[derive(Serialize, Deserialize)]
enum CompactLight {
    Checked(Vec<CompactFinding>),
    Unchecked(u32),
    Unsupported(u32),
    Skipped(u32),
}

#[derive(Serialize, Deserialize)]
struct CompactFinding {
    line: u32,
    check_id: u16,
    flags: u8,
    message: u32,
    path: Option<u32>,
}

pub(super) fn read_entries(cache_directory: &Path, fingerprint: &str) -> Option<FxHashMap<String, CacheEntry>> {
    let store: CompactStore = read_store(&cache_directory.join(STORE_NAME))?;
    expand(store, fingerprint)
}

pub(super) fn write_entries(
    path: &Path,
    entries: &FxHashMap<String, CacheEntry>,
    fingerprint: &str,
) -> std::io::Result<()> {
    let store = compact(entries, fingerprint)
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidData, "string arena overflow"))?;
    write_store(path, &store)
}

fn compact(entries: &FxHashMap<String, CacheEntry>, fingerprint: &str) -> Option<CompactStore> {
    let mut strings = StringInterner::default();
    for check_id in check_ids(entries) {
        strings.intern(check_id);
    }
    let mut stored: Vec<CompactEntry> = Vec::with_capacity(entries.len());
    for entry in entries.values() {
        stored.push(compact_entry(entry, &mut strings)?);
    }
    Some(CompactStore {
        version: STORE_VERSION,
        toolchain_fingerprint: fingerprint.to_string(),
        strings: StringArena::pack(strings.into_values())?,
        entries: stored,
    })
}

fn check_ids(entries: &FxHashMap<String, CacheEntry>) -> impl Iterator<Item = &str> {
    let collected = entries.values().filter_map(|entry| match &entry.light {
        LightOutcome::Checked(findings) => Some(findings.as_slice()),
        _ => None,
    });
    collected.flatten().map(|finding| finding.check_id.as_str())
}

fn compact_entry(entry: &CacheEntry, strings: &mut StringInterner) -> Option<CompactEntry> {
    let path = entry.key.path.as_str();
    Some(CompactEntry {
        path: entry.key.path.clone(),
        contract_hash: entry.key.contract_hash,
        signature: entry.key.signature,
        content_hash: entry.key.content_hash,
        light: compact_light(&entry.light, path, strings)?,
    })
}

fn compact_light(light: &LightOutcome, path: &str, strings: &mut StringInterner) -> Option<CompactLight> {
    Some(match light {
        LightOutcome::Checked(findings) => {
            let stored = findings.iter().map(|finding| compact_finding(finding, path, strings));
            CompactLight::Checked(stored.collect::<Option<Vec<_>>>()?)
        }
        LightOutcome::Unchecked(reason) => CompactLight::Unchecked(strings.intern(reason)),
        LightOutcome::Unsupported(reason) => CompactLight::Unsupported(strings.intern(reason)),
        LightOutcome::Skipped(reason) => CompactLight::Skipped(strings.intern(reason)),
    })
}

fn compact_finding(finding: &Finding, path: &str, strings: &mut StringInterner) -> Option<CompactFinding> {
    let check_id = u16::try_from(strings.intern(&finding.check_id)).ok()?;
    let divergent = (finding.path != path).then(|| strings.intern(&finding.path));
    Some(CompactFinding {
        line: u32::try_from(finding.line).unwrap_or(u32::MAX),
        check_id,
        flags: pack(finding.severity, finding.kind),
        message: strings.intern(&finding.message),
        path: divergent,
    })
}

fn expand(store: CompactStore, fingerprint: &str) -> Option<FxHashMap<String, CacheEntry>> {
    if store.version != STORE_VERSION || store.toolchain_fingerprint != fingerprint {
        return None;
    }
    if store.entries.len() > ENTRY_LIMIT {
        return None;
    }
    let mut entries = FxHashMap::default();
    entries.reserve(store.entries.len());
    for entry in store.entries {
        let expanded = expand_entry(entry, fingerprint, &store.strings)?;
        entries.insert(expanded.key.path.clone(), expanded);
    }
    Some(entries)
}

fn expand_entry(entry: CompactEntry, fingerprint: &str, strings: &StringArena) -> Option<CacheEntry> {
    let light = expand_light(entry.light, &entry.path, strings)?;
    let key = CacheKey {
        path: entry.path,
        contract_hash: entry.contract_hash,
        signature: entry.signature,
        content_hash: entry.content_hash,
        toolchain_fingerprint: fingerprint.to_string(),
    };
    Some(CacheEntry { key, light })
}

fn expand_light(light: CompactLight, path: &str, strings: &StringArena) -> Option<LightOutcome> {
    Some(match light {
        CompactLight::Checked(findings) => {
            let expanded = findings
                .into_iter()
                .map(|finding| expand_finding(finding, path, strings));
            LightOutcome::Checked(expanded.collect::<Option<Vec<_>>>()?)
        }
        CompactLight::Unchecked(position) => LightOutcome::Unchecked(strings.value(position)?.to_string()),
        CompactLight::Unsupported(position) => LightOutcome::Unsupported(strings.value(position)?.to_string()),
        CompactLight::Skipped(position) => LightOutcome::Skipped(strings.value(position)?.to_string()),
    })
}

fn expand_finding(finding: CompactFinding, path: &str, strings: &StringArena) -> Option<Finding> {
    let (severity, kind) = unpack(finding.flags);
    let path = match finding.path {
        Some(position) => strings.value(position)?.to_string(),
        None => path.to_string(),
    };
    Some(Finding {
        path,
        line: finding.line as usize,
        check_id: strings.value(u32::from(finding.check_id))?.to_string(),
        severity,
        message: strings.value(finding.message)?.to_string(),
        kind,
    })
}

fn pack(severity: Severity, kind: FindingKind) -> u8 {
    (u8::from(severity == Severity::Warning) * WARNING_FLAG)
        | (u8::from(kind == FindingKind::Verification) * VERIFICATION_FLAG)
}

fn unpack(flags: u8) -> (Severity, FindingKind) {
    let severity = if flags & WARNING_FLAG == 0 {
        Severity::Error
    } else {
        Severity::Warning
    };
    let kind = if flags & VERIFICATION_FLAG == 0 {
        FindingKind::Code
    } else {
        FindingKind::Verification
    };
    (severity, kind)
}
