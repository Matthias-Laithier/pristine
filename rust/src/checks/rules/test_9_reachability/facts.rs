use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::files::classification::is_generated;
use crate::files::path_roles::{PYTEST_CONFTEST, TEST_FILE_NAME, holds_test_material, is_test_path};
use crate::imports::barrels::{PACKAGE_INIT, SCRIPT_INDEX_NAMES, is_pure_barrel};
use crate::imports::edges::SourceFile;
use crate::imports::rust_imports::is_rust_test_support;

const MIN_NON_BLANK_LINES: usize = 20;
pub(super) const PYTHON_ECOSYSTEM: &str = "python";
pub(super) const SCRIPT_ECOSYSTEM: &str = "script";
pub(super) const RUST_ECOSYSTEM: &str = "rust";
pub(super) const PYTHON_SUFFIX: &str = ".py";
pub(super) const RUST_SUFFIX: &str = ".rs";
pub(super) const SCRIPT_SUFFIXES: &[&str] = &[".ts", ".tsx", ".js", ".jsx", ".mjs", ".cjs", ".mts", ".cts"];
const TYPE_DECLARATION_SUFFIXES: &[&str] = &[".d.ts", ".d.mts", ".d.cts"];
const EXEMPT_FILE_NAMES: &[&str] = &["types.py", "schemas.py", "__main__.py", "conftest.py", "paths.py"];
const CARGO_EXEMPT_FILE_NAMES: &[&str] = &["build.rs", "testutil.rs", "test_util.rs", "test_utils.rs", "testing.rs"];
const CARGO_EXEMPT_DIRECTORIES: &[&str] = &["benches", "examples", "test_helpers"];

static PYTHON_MODULE_RUN: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"['"]-m['"]\s*,\s*['"]([A-Za-z_][\w.]*)['"]"#).ok());

fn is_test_file_name(name: &str) -> bool {
    name == PYTEST_CONFTEST || ((name.contains("test") || name.contains(".spec.")) && TEST_FILE_NAME.is_match(name))
}

pub(super) fn is_test(path: &str, directory_cache: &mut FxHashMap<String, bool>) -> bool {
    if is_rust_test_support(path) {
        return true;
    }
    if path.contains("//") || path.ends_with('/') {
        return is_test_path(Path::new(path));
    }
    let slash = path.rfind('/');
    if is_test_file_name(slash.map_or(path, |slash| &path[slash + 1..])) {
        return true;
    }
    let Some(parent) = slash.filter(|slash| *slash > 0).map(|slash| &path[..slash]) else {
        return false;
    };
    if let Some(cached) = directory_cache.get(parent) {
        return *cached;
    }
    let holds = parent.split('/').any(holds_test_material);
    directory_cache.insert(parent.to_string(), holds);
    holds
}

pub(super) fn ecosystem(path: &str) -> Option<&'static str> {
    let name = path.rsplit_once('/').map_or(path, |(_, name)| name);
    let dot = name.rfind('.').filter(|dot| *dot > 0)?;
    let suffix = &name[dot..];
    let lowercase = suffix.to_lowercase();
    let known = |suffixes: &[&str]| suffixes.contains(&suffix) || suffixes.contains(&lowercase.as_str());
    if known(&[PYTHON_SUFFIX]) {
        return Some(PYTHON_ECOSYSTEM);
    }
    if known(&[RUST_SUFFIX]) {
        return Some(RUST_ECOSYSTEM);
    }
    known(SCRIPT_SUFFIXES).then_some(SCRIPT_ECOSYSTEM)
}

fn is_line_break(character: char) -> bool {
    matches!(
        character,
        '\r' | '\n' | '\u{0b}' | '\u{0c}' | '\u{1c}' | '\u{1d}' | '\u{1e}' | '\u{85}' | '\u{2028}' | '\u{2029}'
    )
}

pub(super) fn has_enough_lines(text: &str) -> bool {
    let separator: fn(char) -> bool = if text.contains('\r') && !text.contains('\n') {
        is_line_break
    } else {
        |character| character == '\n'
    };
    text.split(separator)
        .filter(|line| !line.trim().is_empty())
        .take(MIN_NON_BLANK_LINES)
        .count()
        >= MIN_NON_BLANK_LINES
}

pub(super) fn dash_m_modules(path: &str, text: &str) -> Vec<String> {
    let Some(pattern) = PYTHON_MODULE_RUN
        .as_ref()
        .filter(|_| path.ends_with(PYTHON_SUFFIX) && text.contains("-m"))
    else {
        return Vec::new();
    };
    let mut seen = FxHashSet::default();
    pattern
        .captures_iter(text)
        .filter_map(|captures| captures.get(1).map(|found| found.as_str()))
        .filter(|module| !module.is_empty() && seen.insert(*module))
        .map(str::to_string)
        .collect()
}

fn exempt_suffix(name: &str) -> bool {
    let Some(dot) = name.rfind('.').filter(|dot| *dot > 0) else {
        return false;
    };
    if !name[..dot].contains('.') {
        return false;
    }
    let lowercase = name.to_lowercase();
    TYPE_DECLARATION_SUFFIXES
        .iter()
        .any(|suffix| lowercase.ends_with(suffix))
        || lowercase.contains(".stories.")
        || lowercase.contains(".config.")
}

fn is_migration(parent: &str, cache: &mut FxHashMap<String, bool>) -> bool {
    *cache.entry(parent.to_string()).or_insert_with(|| {
        parent.split('/').any(|component| {
            let component = component.to_lowercase();
            matches!(component.as_str(), "alembic" | "migrate") || component.contains("migration")
        })
    })
}

fn is_cargo_exempt(path: &str, name: &str) -> bool {
    if !path.ends_with(RUST_SUFFIX) {
        return false;
    }
    CARGO_EXEMPT_FILE_NAMES.contains(&name) || path.split('/').any(|part| CARGO_EXEMPT_DIRECTORIES.contains(&part))
}

pub(super) fn is_path_exempt(path: &str, migration_cache: &mut FxHashMap<String, bool>) -> bool {
    let slash = path.rfind('/');
    let name = slash.map_or(path, |slash| &path[slash + 1..]);
    if EXEMPT_FILE_NAMES.contains(&name) || exempt_suffix(name) || is_cargo_exempt(path, name) {
        return true;
    }
    if let Some(parent) = slash.filter(|slash| *slash > 0).map(|slash| &path[..slash])
        && is_migration(parent, migration_cache)
    {
        return true;
    }
    SCRIPT_INDEX_NAMES.contains(&name) && is_pure_barrel(path, "")
}

pub(super) fn is_content_exempt(path: &str, source: &SourceFile) -> bool {
    let name = path.rsplit_once('/').map_or(path, |(_, name)| name);
    let text = source.text();
    is_generated(text) || !has_enough_lines(text) || (name == PACKAGE_INIT && is_pure_barrel(path, text))
}

#[cfg(test)]
mod tests {
    use super::has_enough_lines;

    #[test]
    fn counts_twenty_nonblank_lines_including_cr_only_files() {
        let cr_only: Vec<String> = (0..20).map(|index| format!("value_{index} = {index}")).collect();
        assert!(has_enough_lines(&cr_only.join("\r")));
        let nineteen: Vec<String> = (0..19).map(|index| format!("value_{index} = {index}")).collect();
        assert!(!has_enough_lines(&nineteen.join("\r")));
        assert!(!has_enough_lines("def tiny() -> int:\n    return 1\n"));
    }
}
