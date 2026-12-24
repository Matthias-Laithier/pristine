use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, MutexGuard};

use rustc_hash::FxHashMap;
use toml::Value;

use super::paths::{path_text, realpath, relative_to};
use super::schema::{Contract, ContractError, parse_contract};

pub const CONTRACT_FILE: &str = "pristine.toml";
pub const PYPROJECT_FILE: &str = "pyproject.toml";
const MAX_CACHE_ENTRIES: usize = 256;
static CACHE: LazyLock<Mutex<ContractCache>> = LazyLock::new(|| Mutex::new(ContractCache::default()));

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct FileStamp {
    device: u64,
    inode: u64,
    size: u64,
    modified_ns: i128,
    changed_ns: i128,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct ContractCacheKey {
    file_path: String,
    current: String,
    root_dir: String,
    is_pyproject: bool,
    stamp: FileStamp,
}

#[derive(Default)]
struct ContractCache {
    entries: FxHashMap<ContractCacheKey, (Option<Contract>, u64)>,
    tick: u64,
}

pub(super) fn lock_cache<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(unix)]
fn metadata_stamp(metadata: &fs::Metadata) -> Option<FileStamp> {
    use std::os::unix::fs::MetadataExt as _;
    Some(FileStamp {
        device: metadata.dev(),
        inode: metadata.ino(),
        size: metadata.size(),
        modified_ns: i128::from(metadata.mtime()) * 1_000_000_000 + i128::from(metadata.mtime_nsec()),
        changed_ns: i128::from(metadata.ctime()) * 1_000_000_000 + i128::from(metadata.ctime_nsec()),
    })
}

#[cfg(not(unix))]
fn metadata_stamp(metadata: &fs::Metadata) -> Option<FileStamp> {
    let ns = metadata
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_nanos();
    let modified_ns = i128::try_from(ns).unwrap_or(i128::MAX);
    Some(FileStamp {
        device: 0,
        inode: 0,
        size: metadata.len(),
        modified_ns,
        changed_ns: modified_ns,
    })
}

pub(super) fn file_stamp(file: &Path) -> Option<FileStamp> {
    metadata_stamp(&fs::metadata(file).ok().filter(fs::Metadata::is_file)?)
}

pub(super) fn dir_stamp(dir: &Path) -> Option<FileStamp> {
    metadata_stamp(&fs::metadata(dir).ok().filter(fs::Metadata::is_dir)?)
}

fn contract_error_text(error: &std::io::Error) -> String {
    let rendered = error.to_string();
    rendered
        .rfind(" (os error ")
        .map_or(rendered.as_str(), |i| &rendered[..i])
        .to_string()
}

fn utf8_error(shown: &str, bytes: &[u8], error: std::str::Utf8Error) -> ContractError {
    let pos = error.valid_up_to();
    let byte = bytes.get(pos).copied().unwrap_or(0);
    let reason = match (error.error_len(), byte) {
        (None, _) => "unexpected end of data",
        (Some(_), 0x80..=0xc1 | 0xf5..=0xff) => "invalid start byte",
        _ => "invalid continuation byte",
    };
    let msg =
        format!("invalid UTF-8 in {shown}: 'utf-8' codec can't decode byte 0x{byte:02x} in position {pos}: {reason}");
    ContractError::new(shown, msg)
}

fn read_toml(file: &Path, shown: &str) -> Result<toml::Table, ContractError> {
    let bytes = fs::read(file).map_err(|error| {
        ContractError::new(
            shown,
            format!("could not read {shown}: {}", contract_error_text(&error)),
        )
    })?;
    let text = std::str::from_utf8(&bytes).map_err(|error| utf8_error(shown, &bytes, error))?;
    match text
        .parse::<Value>()
        .map_err(|error| ContractError::new(shown, format!("invalid TOML in {shown}: {error}")))?
    {
        Value::Table(document) => Ok(document),
        _ => Err(ContractError::new(shown, "TOML document root is not a table")),
    }
}

fn lookup(key: &ContractCacheKey) -> Option<Option<Contract>> {
    let mut guard = lock_cache(&CACHE);
    guard.tick += 1;
    let tick = guard.tick;
    let entry = guard.entries.get_mut(key)?;
    entry.1 = tick;
    Some(entry.0.clone())
}

fn store(key: ContractCacheKey, contract: &Option<Contract>) {
    let mut guard = lock_cache(&CACHE);
    guard.tick += 1;
    let tick = guard.tick;
    if guard.entries.len() >= MAX_CACHE_ENTRIES
        && !guard.entries.contains_key(&key)
        && let Some(oldest) = guard
            .entries
            .iter()
            .min_by_key(|(_, (_, seen))| *seen)
            .map(|(entry_key, _)| entry_key.clone())
    {
        guard.entries.remove(&oldest);
    }
    guard.entries.insert(key, (contract.clone(), tick));
}

fn parse_document(file: &Path, shown: &str, root: &str, is_py: bool) -> Result<Option<Contract>, ContractError> {
    let document = read_toml(file, shown)?;
    if !is_py {
        return parse_contract(&document, shown, Some(root)).map(Some);
    }
    let Some(section) = document
        .get("tool")
        .and_then(Value::as_table)
        .and_then(|t| t.get("pristine"))
    else {
        return Ok(None);
    };
    let Some(section) = section.as_table() else {
        return Err(ContractError::new(shown, "[tool.pristine] must be a TOML table"));
    };
    parse_contract(section, shown, Some(root)).map(Some)
}

fn cached_contract(
    file: &Path,
    current: &str,
    root_dir: &str,
    is_pyproject: bool,
    stamp: FileStamp,
) -> Result<Option<Contract>, ContractError> {
    let key = ContractCacheKey {
        file_path: path_text(file),
        current: current.to_string(),
        root_dir: root_dir.to_string(),
        is_pyproject,
        stamp,
    };
    if let Some(contract) = lookup(&key) {
        return Ok(contract);
    }
    let shown = relative_to(&path_text(&realpath(file)), current);
    let result = parse_document(file, &shown, root_dir, is_pyproject);
    if let Ok(contract) = &result {
        store(key, contract);
    }
    result
}

pub(super) type DirMatch = (PathBuf, FileStamp, Option<Contract>);

pub(super) fn contract_in_directory(directory: &Path, current: &str) -> Result<Option<DirMatch>, ContractError> {
    for name in [CONTRACT_FILE, PYPROJECT_FILE] {
        let file = directory.join(name);
        if let Some(stamp) = file_stamp(&file) {
            let contract = cached_contract(&file, current, &path_text(directory), name == PYPROJECT_FILE, stamp)?;
            return Ok(Some((file, stamp, contract)));
        }
    }
    Ok(None)
}
