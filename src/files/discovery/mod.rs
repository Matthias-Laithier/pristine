mod changed;
mod expand;
mod git_fast;
mod glob;
mod listing;
mod segment;
mod walk;

pub use self::changed::{discover_changed_files, discover_changed_lines};
pub use self::expand::{discover_files, display_path, display_paths, expand, missing_paths, relative_to};
pub use self::glob::{ExcludeMatcher, exclude_matcher, glob_translate, is_excluded};
pub use self::listing::IGNORED_DIRECTORY_NAMES;
pub use self::walk::walked_files;

#[cfg(test)]
#[path = "tests.rs"]
mod tests;

#[cfg(test)]
#[path = "walk_tests.rs"]
mod walk_tests;
