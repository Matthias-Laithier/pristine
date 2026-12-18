mod consts;
mod diff;
mod hunks;
mod listing;
mod process;
mod untracked;

pub mod ignore;
pub mod index;

pub use self::consts::{
    CACHED_OPTION, CHANGED_DIFF_OPTIONS, DEFAULT_BRANCH_FALLBACKS, DEFAULT_BRANCH_HEAD, DIRECTORY_SEPARATOR,
    EDITED_DIFF_OPTIONS, EXCLUDE_STANDARD_OPTION, GIT_ENTRY, GIT_TIMEOUT_SECONDS, LINE_DIFF_OPTIONS,
    MAX_ENTRY_NAME_BYTES, NATIVE_PATHSPEC_MAGIC, NATIVE_UNSUPPORTED_VARIABLES, OCTAL_BASE, OTHERS_OPTION,
    PARALLEL_DIRECTORY_THRESHOLD, UNCHANGED_LINE_COUNTS, UNIGNORED_FILES,
};
pub use self::diff::{
    changed_files, default_branch, edited_since_default_branch, is_complete_history, ref_exists, unescape_git_path,
};
pub use self::hunks::{changed_line_ranges, parse_unified_hunks, parse_unified_hunks_map};
pub use self::ignore::IGNORE_FILE;
pub use self::process::{
    LsFilesCacheGuard, cache_ls_files, content_edited, git_output, ls_files, ls_files_with_paths, repository_root,
    tracked_files,
};

#[cfg(test)]
#[path = "ignore_tests.rs"]
mod ignore_tests;

#[cfg(test)]
#[path = "tests/mod.rs"]
mod tests;
