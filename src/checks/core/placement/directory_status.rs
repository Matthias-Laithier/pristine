use std::borrow::Cow;
use std::cell::RefCell;

use rustc_hash::FxHashMap;

use crate::files::path_roles::{VENDORED_DIRECTORIES, holds_test_material};
use crate::files::paths::pure_path_string;

const PLACED_FOLDERS: &[&str] = &[
    "gen", "codegen", "dist", "build", "out", "esm", "cjs", "alembic", "migrate",
];
const SAMPLE_FOLDERS: &[&str] = &[
    "template",
    "templates",
    "example",
    "examples",
    "stories",
    "storybook",
    "docs",
    "doc",
];

thread_local! {
    static DIRECTORY_STATUS_CACHE: RefCell<FxHashMap<String, (bool, bool)>> = RefCell::new(FxHashMap::default());
}

fn part_status(part: &str) -> Option<bool> {
    let lower;
    let low = if part.is_ascii() && !part.bytes().any(|byte| byte.is_ascii_uppercase()) {
        part
    } else {
        lower = part.to_lowercase();
        lower.as_str()
    };
    if low.starts_with('.') || low.ends_with("generated") || low.contains("migration") || PLACED_FOLDERS.contains(&low)
    {
        return None;
    }
    Some(!SAMPLE_FOLDERS.contains(&low))
}

fn directory_status_uncached(directory: &str) -> (bool, bool) {
    if directory.is_empty() || directory == "." {
        return (true, true);
    }
    let weird = directory.contains("//") || directory.contains("/./");
    let normalized = if weird {
        Cow::Owned(pure_path_string(directory))
    } else {
        Cow::Borrowed(directory)
    };
    let mut sample = true;
    for part in normalized.split('/').filter(|part| !part.is_empty()) {
        if VENDORED_DIRECTORIES.contains(part) || holds_test_material(part) {
            return (false, false);
        }
        let Some(part_sample) = part_status(part) else {
            return (false, false);
        };
        sample &= part_sample;
    }
    (true, sample)
}

pub(crate) fn directory_status(directory: &str) -> (bool, bool) {
    DIRECTORY_STATUS_CACHE.with(|cache| {
        let cached = cache.borrow().get(directory).copied();
        if let Some(status) = cached {
            return status;
        }
        let status = directory_status_uncached(directory);
        let mut cache = cache.borrow_mut();
        if cache.len() >= 16_384 {
            cache.clear();
        }
        cache.insert(directory.to_string(), status);
        status
    })
}
