pub mod classification;
pub mod discovery;
pub mod git;
pub mod paths;

pub use classification::roles as path_roles;
pub use classification::roles::{
    CACHE_DIRECTORIES, JEST_TEST_FOLDER, PYTEST_CONFTEST, RESULT_CACHE_DIRECTORY, TEST_FILE_NAME, TEST_FOLDER,
    TEST_SUPPORT_FOLDERS, VENDORED_DIRECTORIES, holds_test_material, is_cache, is_test_file, is_test_folder,
    is_test_path, is_vendored,
};
pub use classification::rust_targets::{
    RUST_TEST_SUPPORT_FILES, is_non_production_rust_or_test_support_target, is_non_production_rust_target,
};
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
pub use paths::{
    FileStat, PathResolver, abspath, current_dir, discovered_file_stat, discovered_file_stats, discovery_resolver,
    exists, fresh_file_stats, is_ancestor, is_dir, is_file, is_symlink, join_path, lstat, normpath, python_name,
    python_suffix, realpath, record_discovered_file_stat, stat,
};

#[cfg(test)]
pub(crate) mod test_support;
