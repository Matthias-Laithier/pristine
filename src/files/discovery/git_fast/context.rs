use std::sync::atomic::{AtomicBool, Ordering};

use rustc_hash::FxHashSet;

use crate::files::classification::roles::{CACHE_DIRECTORIES, VENDORED_DIRECTORIES};
use crate::files::paths::FileStat;

pub(crate) struct FastEntry {
    pub name: String,
    pub stat: Option<FileStat>,
    pub is_symlink: bool,
}

pub(super) struct WalkContext {
    pub tracked: FxHashSet<String>,
    pub gitlinks: FxHashSet<String>,
    tracked_lower: FxHashSet<String>,
    gitlinks_lower: FxHashSet<String>,
    pub ignore_case: bool,
    pub want_stats: bool,
    abort: AtomicBool,
}

impl WalkContext {
    pub(super) fn new(
        tracked: FxHashSet<String>,
        gitlinks: FxHashSet<String>,
        ignore_case: bool,
        want_stats: bool,
    ) -> Self {
        let tracked_lower = if ignore_case {
            tracked.iter().map(|path| path.to_ascii_lowercase()).collect()
        } else {
            FxHashSet::default()
        };
        let gitlinks_lower = if ignore_case {
            gitlinks.iter().map(|path| path.to_ascii_lowercase()).collect()
        } else {
            FxHashSet::default()
        };
        Self {
            tracked,
            gitlinks,
            tracked_lower,
            gitlinks_lower,
            ignore_case,
            want_stats,
            abort: AtomicBool::new(false),
        }
    }

    pub(super) fn is_tracked(&self, rel_path: &str) -> bool {
        self.tracked.contains(rel_path) || self.is_gitlink(rel_path)
    }

    pub(super) fn is_gitlink(&self, rel_path: &str) -> bool {
        if self.gitlinks.contains(rel_path) {
            return true;
        }
        self.ignore_case && self.gitlinks_lower.contains(&rel_path.to_ascii_lowercase())
    }

    pub(super) fn is_inside_gitlink(&self, dir_rel: &str) -> bool {
        if dir_rel.is_empty() || self.gitlinks.is_empty() {
            return false;
        }
        let matches = |links: &FxHashSet<String>, target: &str| {
            links.iter().any(|link| {
                target == link
                    || (target.starts_with(link.as_str()) && target.as_bytes().get(link.len()) == Some(&b'/'))
            })
        };
        if self.ignore_case {
            matches(&self.gitlinks_lower, &dir_rel.to_ascii_lowercase())
        } else {
            matches(&self.gitlinks, dir_rel)
        }
    }

    pub(super) fn is_case_shadowed(&self, rel_path: &str) -> bool {
        self.ignore_case && !self.is_tracked(rel_path) && self.tracked_lower.contains(&rel_path.to_ascii_lowercase())
    }

    pub(super) fn aborted(&self) -> bool {
        self.abort.load(Ordering::Relaxed)
    }

    pub(super) fn set_abort(&self) {
        self.abort.store(true, Ordering::Relaxed);
    }
}

pub(super) fn is_ignored_dir(name: &str) -> bool {
    VENDORED_DIRECTORIES.contains(name) || CACHE_DIRECTORIES.contains(name)
}

pub(super) fn join_rel(prefix: &str, name: &str) -> String {
    if prefix.is_empty() {
        return name.to_string();
    }
    let mut joined = String::with_capacity(prefix.len() + 1 + name.len());
    joined.push_str(prefix);
    joined.push('/');
    joined.push_str(name);
    joined
}
