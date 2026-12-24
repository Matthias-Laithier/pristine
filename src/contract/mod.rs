use std::cell::RefCell;
use std::path::{Path, PathBuf};

use rustc_hash::FxHashMap;

mod cache;
mod glob;
mod models;
mod paths;
mod schema;

use cache::{FileStamp, contract_in_directory, dir_stamp, file_stamp};
use paths::{current_dir, directory_anchor, path_text, realpath, relative_to};

pub use cache::{CONTRACT_FILE, PYPROJECT_FILE};
pub use glob::{cwd_exclude_patterns, matches_glob};
pub use schema::{
    BoundaryRule, Contract, ContractError, ForbiddenImportRule, OwnershipRule, RepoContract, parse_contract,
};

const MAX_DIR_CACHE: usize = 256;

struct MatchedDir {
    file: PathBuf,
    stamp: FileStamp,
    current: String,
    contract: Option<Contract>,
    has_git: bool,
}

enum DirState {
    Empty { has_git: bool },
    Matched(Box<MatchedDir>),
}

struct DirEntry {
    stamp: FileStamp,
    state: DirState,
}

thread_local! {
    static DIR_CACHE: RefCell<FxHashMap<PathBuf, DirEntry>> = RefCell::new(FxHashMap::default());
}

enum ProbeResult {
    Contract(Box<Contract>),
    Stop,
    Continue,
}

fn probe_from_entry(entry: &DirEntry, current: &str) -> Option<ProbeResult> {
    match &entry.state {
        DirState::Empty { has_git } => Some(if *has_git {
            ProbeResult::Stop
        } else {
            ProbeResult::Continue
        }),
        DirState::Matched(m) => {
            if m.current != current || file_stamp(&m.file) != Some(m.stamp) {
                return None;
            }
            if let Some(contract) = &m.contract {
                Some(ProbeResult::Contract(Box::new(contract.clone())))
            } else if m.has_git {
                Some(ProbeResult::Stop)
            } else {
                Some(ProbeResult::Continue)
            }
        }
    }
}

fn check_cached_dir(directory: &Path, current: &str, stamp: FileStamp) -> Option<ProbeResult> {
    DIR_CACHE.with(|cell| {
        let map = cell.borrow();
        let entry = map.get(directory)?;
        (entry.stamp == stamp).then(|| probe_from_entry(entry, current))?
    })
}

fn store_dir_entry(directory: &Path, entry: DirEntry) {
    DIR_CACHE.with(|cell| {
        let mut map = cell.borrow_mut();
        if map.len() >= MAX_DIR_CACHE && !map.contains_key(directory) {
            map.clear();
        }
        map.insert(directory.to_path_buf(), entry);
    });
}

fn probe_directory(directory: &Path, current: &str) -> Result<ProbeResult, ContractError> {
    let d_stamp = dir_stamp(directory);
    if let Some(stamp) = d_stamp
        && let Some(hit) = check_cached_dir(directory, current, stamp)
    {
        return Ok(hit);
    }
    let matched = contract_in_directory(directory, current)?;
    let has_git = matched.as_ref().is_none_or(|(_, _, c)| c.is_none()) && directory.join(".git").exists();
    let result = match &matched {
        Some((_, _, Some(contract))) => ProbeResult::Contract(Box::new(contract.clone())),
        _ if has_git => ProbeResult::Stop,
        _ => ProbeResult::Continue,
    };
    if let Some(stamp) = d_stamp {
        let state = match matched {
            Some((file, file_stamp, contract)) => DirState::Matched(Box::new(MatchedDir {
                file,
                stamp: file_stamp,
                current: current.to_string(),
                contract,
                has_git,
            })),
            None => DirState::Empty { has_git },
        };
        store_dir_entry(directory, DirEntry { stamp, state });
    }
    Ok(result)
}

pub fn load_contract(start: Option<&Path>) -> Result<Contract, ContractError> {
    let current = path_text(&current_dir());
    let start = realpath(start.unwrap_or_else(|| Path::new(".")));
    for directory in directory_anchor(&start).ancestors() {
        match probe_directory(directory, &current)? {
            ProbeResult::Contract(contract) => return Ok(*contract),
            ProbeResult::Stop => break,
            ProbeResult::Continue => {}
        }
    }
    Ok(Contract::default())
}

pub fn contract_relative(path: &str, root_dir: Option<&str>) -> String {
    let Some(root_dir) = root_dir else {
        return path.to_string();
    };
    relative_to(&path_text(&realpath(Path::new(path))), root_dir)
}

#[cfg(test)]
#[path = "tests/loading.rs"]
mod tests;
