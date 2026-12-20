mod consts;
mod diff;
mod hunks;
mod process;

pub use self::consts::{
    CHANGED_DIFF_OPTIONS, DEFAULT_BRANCH_FALLBACKS, DEFAULT_BRANCH_HEAD, EDITED_DIFF_OPTIONS, GIT_ENTRY,
    GIT_TIMEOUT_SECONDS, LINE_DIFF_OPTIONS, OCTAL_BASE, UNCHANGED_LINE_COUNTS, UNIGNORED_FILES,
};
pub use self::diff::{
    changed_files, default_branch, edited_since_default_branch, is_complete_history, ref_exists, unescape_git_path,
};
pub use self::hunks::{changed_line_ranges, parse_unified_hunks, parse_unified_hunks_map};
pub use self::process::{
    LsFilesCacheGuard, cache_ls_files, content_edited, git_output, ls_files, ls_files_with_paths, repository_root,
    tracked_files,
};
pub(crate) use self::process::{
    SharedLsFilesCache, attach_ls_files_cache, current_ls_files_cache, ls_files_cached_arc,
};

#[cfg(test)]
#[path = "tests/mod.rs"]
mod tests;
