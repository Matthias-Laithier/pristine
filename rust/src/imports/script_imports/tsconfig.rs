use std::cell::RefCell;

use rustc_hash::FxHashMap;

pub use super::tsconfig_loader::alias_targets;
use crate::imports::edges::{cwd_realpath, realpath};
use crate::imports::paths::{dirname, needs_normalization};
use crate::imports::script_imports::tsconfig_loader::{TsConfigProbeRecorder, TsPathConfig, dir_ts_config_recorded};

#[derive(Debug, Default)]
pub struct TsConfigLookup {
    cache: FxHashMap<String, Option<TsPathConfig>>,
    resolved: FxHashMap<String, String>,
    git_roots: Option<FxHashMap<String, Option<String>>>,
    recorder: Option<TsConfigProbeRecorder>,
}

thread_local! {
    static SESSION: RefCell<SessionState> = RefCell::new(SessionState::default());
}

#[derive(Debug, Default)]
struct SessionState {
    active: usize,
    lookup: Option<TsConfigLookup>,
}

impl TsConfigLookup {
    pub fn new(git_roots: Option<FxHashMap<String, Option<String>>>) -> Self {
        Self {
            git_roots,
            ..Self::default()
        }
    }

    pub(crate) fn with_recorder() -> Self {
        Self {
            recorder: Some(TsConfigProbeRecorder::default()),
            ..Self::default()
        }
    }

    pub(crate) fn into_recorder(self) -> Option<TsConfigProbeRecorder> {
        self.recorder
    }

    fn cache_resolved(&mut self, path: &str, resolved: String) -> String {
        self.resolved.insert(path.to_string(), resolved.clone());
        resolved
    }

    fn resolve_candidate(&mut self, path: &str, parent: &str, leaf: &str) -> String {
        let candidate = if parent == "/" {
            format!("/{leaf}")
        } else {
            format!("{parent}/{leaf}")
        };
        let resolved = match std::fs::symlink_metadata(&candidate) {
            Ok(meta) if meta.file_type().is_symlink() => realpath(&candidate),
            Ok(_) => candidate,
            Err(_) => realpath(&candidate),
        };
        self.cache_resolved(path, resolved)
    }

    fn resolve_uncached(&mut self, path: &str) -> String {
        if path == "/" {
            return self.cache_resolved(path, String::from("/"));
        }
        if needs_normalization(path) {
            return self.cache_resolved(path, realpath(path));
        }
        let (parent, leaf) = path.rsplit_once('/').unwrap_or(("", path));
        let resolved_parent = self.resolve_abs(if parent.is_empty() { "/" } else { parent });
        self.resolve_candidate(path, &resolved_parent, leaf)
    }

    fn resolve_abs(&mut self, path: &str) -> String {
        if let Some(cached) = self.resolved.get(path) {
            return cached.clone();
        }
        self.resolve_uncached(path)
    }

    pub(crate) fn resolve_dir(&mut self, directory: &str, base_dir: Option<&str>) -> String {
        if directory.is_empty() || directory == "." {
            let resolved = base_dir.map(str::to_string).unwrap_or_else(cwd_realpath);
            self.resolved.insert(resolved.clone(), resolved.clone());
            return resolved;
        }
        if directory.starts_with('/') {
            return self.resolve_abs(directory);
        }
        let root = base_dir.map(str::to_string).unwrap_or_else(cwd_realpath);
        self.resolved.insert(root.clone(), root.clone());
        let candidate = if root == "/" {
            format!("/{directory}")
        } else {
            format!("{root}/{directory}")
        };
        self.resolve_abs(&candidate)
    }

    fn has_git(&mut self, candidate: &str) -> bool {
        let exists = match &self.git_roots {
            Some(roots) => roots.get(candidate).map_or_else(
                || std::path::Path::new(candidate).join(".git").exists(),
                |root| root.as_deref() == Some(candidate),
            ),
            None => std::path::Path::new(candidate).join(".git").exists(),
        };
        if let Some(recorder) = self.recorder.as_mut() {
            recorder.record_git(candidate, exists);
        }
        exists
    }

    fn next_candidate(&mut self, candidate: &str) -> Option<String> {
        if self.has_git(candidate) {
            return None;
        }
        let parent = dirname(candidate);
        (parent != candidate).then(|| parent.to_string())
    }

    fn walk_config(&mut self, start: &str) -> Option<TsPathConfig> {
        let mut visited = Vec::new();
        let mut candidate = start.to_string();
        let found = loop {
            if let Some(cached) = self.cache.get(&candidate) {
                break cached.clone();
            }
            visited.push(candidate.clone());
            if let Some(config) = dir_ts_config_recorded(std::path::Path::new(&candidate), self.recorder.as_mut()) {
                break Some(config);
            }
            let Some(parent) = self.next_candidate(&candidate) else {
                break None;
            };
            candidate = parent;
        };
        for directory in visited {
            self.cache.insert(directory, found.clone());
        }
        found
    }

    pub fn find(&mut self, directory: &str, base_dir: Option<&str>) -> Option<TsPathConfig> {
        let start = self.resolve_dir(directory, base_dir);
        if let Some(recorder) = self.recorder.as_mut() {
            recorder.record_dir(directory, &start);
        }
        self.walk_config(&start)
    }
}

pub fn enter_tsconfig_cache(git_roots: Option<FxHashMap<String, Option<String>>>) {
    SESSION.with(|session| {
        let mut session = session.borrow_mut();
        session.active += 1;
        if session.lookup.is_none() {
            session.lookup = Some(TsConfigLookup::new(git_roots));
        }
    });
}

pub fn exit_tsconfig_cache() {
    SESSION.with(|session| {
        let mut session = session.borrow_mut();
        session.active = session.active.saturating_sub(1);
        if session.active == 0 {
            session.lookup = None;
        }
    });
}

fn active_lookup(session: &mut SessionState) -> Option<&mut TsConfigLookup> {
    if session.active == 0 {
        return None;
    }
    session.lookup.as_mut()
}

pub fn active_tsconfig_lookup<R>(action: impl FnOnce(&mut TsConfigLookup) -> R) -> R {
    SESSION.with(|session| {
        let mut session = session.borrow_mut();
        if let Some(lookup) = active_lookup(&mut session) {
            return action(lookup);
        }
        let mut temporary = TsConfigLookup::default();
        action(&mut temporary)
    })
}

pub fn find_ts_config(directory: &str) -> Option<TsPathConfig> {
    active_tsconfig_lookup(|lookup| lookup.find(directory, None))
}
