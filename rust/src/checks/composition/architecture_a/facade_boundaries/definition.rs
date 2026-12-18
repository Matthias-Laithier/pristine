pub use super::super::common::{SCRIPT_NOISE, Sources, dir_of};
use crate::files::paths::pure_path_string;
use crate::imports::repository::roots::parent_dir;
use regex::RegexBuilder;
use rustc_hash::{FxHashMap, FxHashSet};
use std::sync::LazyLock;
pub const CHECK_ID: &str = "DEP-8";
pub const PYTHON_INIT: &str = "__init__.py";
pub const ROOT_DIRS: &[&str] = &[".", "src", "app", "packages", "apps"];
pub const INTERNAL_FOLDERS: &[&str] = &["internal", "_internal"];
pub const PRIVATE_MESSAGE: &str =
    "imports private internal module '{}' across directory boundaries; expose a public contract instead";
pub const SUMMARY: &str = concat!(
    "Cross-directory imports that bypass a directory's public facade (index.{ts,tsx,js,jsx} with exports, Python subpackage __init__.py re-exports in __all__, or Rust mod.rs/lib.rs pub use re-exports of private modules) ",
    "or import private modules (leading underscore files or internal/_internal directories). Tests are exempt."
);
pub static SCRIPT_EXPORT: LazyLock<Option<regex::Regex>> = LazyLock::new(|| regex::Regex::new(r"\bexport\b").ok());
pub static SCRIPT_LINE_EXPORT: LazyLock<Option<regex::Regex>> =
    LazyLock::new(|| RegexBuilder::new(r"^[ \t]*export\b").multi_line(true).build().ok());
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FacadeKind {
    Python,
    Script,
    Rust,
}
pub type Facade = (String, FxHashSet<String>);
pub type FacadeDir = (String, String, String);
pub type CheckedDirs = FxHashMap<String, String>;
pub type FacadeKey = (String, FacadeKind);
pub type Potential = FxHashMap<FacadeKey, Vec<String>>;
pub type FacadeCache = FxHashMap<FacadeKey, Vec<FacadeDir>>;
pub type Resolved = FxHashMap<FacadeKey, Option<Facade>>;
pub fn pure_parents(path: &str) -> Vec<String> {
    let mut parents = Vec::new();
    let mut current = pure_path_string(path);
    loop {
        let parent = parent_dir(&pure_path_string(&current));
        let done = parent == current;
        if done && parents.last() == Some(&parent) {
            break;
        }
        parents.push(parent.clone());
        if done {
            break;
        }
        current = parent;
    }
    parents
}
pub fn stem_of(name: &str) -> &str {
    match name.rfind('.') {
        Some(index) if index > 0 && index < name.len() - 1 => &name[..index],
        _ => name,
    }
}
fn owner_directory(prefix: &str, parents: &[&str]) -> String {
    if parents.is_empty() && prefix.is_empty() {
        return String::from(".");
    }
    format!("{prefix}{}", parents.join("/"))
}
pub fn private_owner(path: &str) -> Option<String> {
    if !path.contains("/_") && !path.contains("internal") && !path.starts_with('_') {
        return None;
    }
    let parts: Vec<&str> = path
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect();
    let (name, parents) = parts.split_last()?;
    let prefix = if path.starts_with('/') { "/" } else { "" };
    let stem = stem_of(name);
    if stem.starts_with('_') && !(stem.starts_with("__") && stem.ends_with("__")) && stem != "__root" {
        return Some(owner_directory(prefix, parents));
    }
    if !path.contains("internal") {
        return None;
    }
    let index = parents.iter().rposition(|part| INTERNAL_FOLDERS.contains(part))?;
    let owner = owner_directory(prefix, &parents[..index]);
    if ROOT_DIRS.contains(&owner.as_str()) {
        return Some(format!("{prefix}{}", parents[..=index].join("/")));
    }
    Some(owner)
}
