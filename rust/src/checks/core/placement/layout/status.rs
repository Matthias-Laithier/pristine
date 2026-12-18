use std::borrow::Cow;
use std::cell::RefCell;

use rustc_hash::FxHashMap;

use crate::files::path_roles::{VENDORED_DIRECTORIES, holds_test_material};
use crate::files::paths::pure_path_string;
use crate::imports::paths::splitext;

pub(super) const CHECK_ID: &str = "STR-9";
pub(super) const TARGET_FILES: usize = 8;
pub(super) const HARD_LIMIT_FILES: usize = 15;
pub(super) const SCRIPT_SUFFIXES: &[&str] = &[".ts", ".tsx", ".mts", ".cts", ".js", ".jsx", ".mjs", ".cjs"];
pub(super) const CODE_SUFFIXES: &[&str] = &[
    ".ts", ".tsx", ".mts", ".cts", ".js", ".jsx", ".mjs", ".cjs", ".py", ".pyi", ".rs",
];
pub(super) const ROUTING_FOLDERS: &[&str] = &["app", "pages", "routes", "functions", "api"];
pub(super) const PRESCRIBED_FOLDERS: &[&str] = &["services", "scripts", "bin", "cmd", "static", "public"];
pub(super) const VAGUE_NAMES: &[&str] = &["common", "misc", "helpers", "utils", "util"];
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

pub(super) fn is_code_name(name: &str) -> bool {
    let Some(dot) = name.rfind('.') else {
        return false;
    };
    if dot == 0 || name.ends_with(".d.ts") || name.contains(".stories.") {
        return false;
    }
    let suffix = if name.starts_with('.') {
        splitext(name).1
    } else {
        &name[dot..]
    };
    if CODE_SUFFIXES.contains(&suffix) {
        return true;
    }
    if suffix.is_ascii() && !suffix.bytes().any(|byte| byte.is_ascii_uppercase()) {
        return false;
    }
    CODE_SUFFIXES.contains(&suffix.to_lowercase().as_str())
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
