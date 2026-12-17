//! File discovery, classification, path roles, and git-backed repository
//! queries.
//!
//! This module ports `pristine/files/` and `pristine/services/git.py`:
//!
//! - [`classification`]: binary/lockfile/prose skips, generated and minified
//!   detection.
//! - [`discovery`]: git-listed discovery with a filesystem fallback, excludes,
//!   changed files and changed lines, missing paths.
//! - [`git`]: `git ls-files`, changed files, changed line ranges, repository
//!   and branch detection. Listings are answered in process and fall back to
//!   the binary only for inputs that cannot be reproduced exactly.
//! - [`git_index`]: repository layout detection, configuration, and direct
//!   `.git/index` decoding for those listings.
//! - [`ignore_rules`]: `.gitignore` matching used by the untracked scan.
//! - [`path_probes`]: filesystem stamps for cached path findings.
//! - [`path_roles`]: vendored, cached, and test path classification.
//! - [`paths`]: pure POSIX path helpers, metadata snapshots, and the
//!   symlink-aware resolver.
//! - [`read_digests`]: content, listing, and signature digests for cached
//!   reads.
//! - [`snapshot`]: repository snapshots used to validate path caches.

pub mod classification;
pub mod discovery;
pub mod git;
pub mod git_index;
pub mod ignore_rules;
pub mod path_probes;
pub mod path_roles;
pub mod paths;
pub mod read_digests;
pub mod snapshot;

#[cfg(test)]
mod test_support;

pub use classification::{
    BINARY_SNIFF_BYTES, GENERATED_MARKER_LINES, SKIP_BINARY_FILE, SKIP_GENERATED, SKIP_LOCKFILE, SKIP_PROSE_OR_DATA,
    is_generated, is_minified, skip_reason,
};
pub use discovery::{
    ExcludeMatcher, IGNORED_DIRECTORY_NAMES, discover_changed_files, discover_changed_lines, discover_files,
    display_path, display_paths, exclude_matcher, expand, glob_translate, is_excluded, missing_paths, relative_to,
    walked_files,
};
pub use git::{
    GIT_ENTRY, UNIGNORED_FILES, cache_ls_files, changed_files, changed_line_ranges, default_branch,
    edited_since_default_branch, git_output, ls_files, ls_files_with_paths, parse_unified_hunks,
    parse_unified_hunks_map, repository_root, tracked_files, unescape_git_path,
};
pub use path_probes::{LAYOUT_EXCLUDED, PathProbes, entry_kind, layout_entries, probe_stamp};
pub use path_roles::{
    CACHE_DIRECTORIES, JEST_TEST_FOLDER, PYTEST_CONFTEST, RESULT_CACHE_DIRECTORY, TEST_FILE_NAME, TEST_FOLDER,
    TEST_SUPPORT_FOLDERS, VENDORED_DIRECTORIES, holds_test_material, is_cache, is_test_file, is_test_folder,
    is_test_path, is_vendored,
};
pub use paths::{
    FileStat, PathResolver, abspath, current_dir, discovered_file_stat, discovered_file_stats, discovery_resolver,
    exists, fresh_file_stats, is_ancestor, is_dir, is_file, is_symlink, join_path, lstat, normpath, python_name,
    python_suffix, realpath, record_discovered_file_stat, stat,
};
pub use read_digests::{
    ABSENT, UNREADABLE, file_signature, link_signature, listing_digest, observed_read, read_digest, signature_of,
    target_digest,
};
pub use snapshot::{CONFIG_NAMES, MISSING, RepoSnapshot, Stamp, StampValue, path_stamp, repo_snapshot};
