use std::borrow::Cow;
use std::path::{Path, PathBuf};

use rustc_hash::FxHashSet;
use tree_sitter::Node;

use crate::files::path_roles::{PYTEST_CONFTEST, TEST_FILE_NAME, holds_test_material};
use crate::files::paths::pure_path_string;
use crate::reports::findings::{Finding, Severity};

#[cfg(test)]
pub(crate) use crate::checks::core::placement::test_support;

pub(crate) fn finding(path: &str, line: usize, check_id: &str, severity: Severity, message: String) -> Finding {
    Finding::code(path, line, check_id, severity, message)
}

pub(crate) fn dir_of(path: &str) -> &str {
    match path.rfind('/') {
        None => "",
        Some(0) => "/",
        Some(index) => &path[..index],
    }
}

pub(crate) fn directory_of(path: &str) -> &str {
    let directory = dir_of(path);
    if directory.is_empty() { "." } else { directory }
}

pub(crate) fn base_name(path: &str) -> &str {
    path.rsplit_once('/').map_or(path, |(_, name)| name)
}

pub(crate) fn is_plain_identifier(node: Node<'_>) -> bool {
    node.parent()
        .is_none_or(|parent| parent.kind() != "attribute" || parent.child_by_field_name("attribute") != Some(node))
}

pub(crate) fn parent_parts(path: &str) -> Vec<&str> {
    dir_of(path)
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect()
}

pub(crate) fn normalized(path: &str) -> Cow<'_, str> {
    if path.is_empty() {
        return Cow::Borrowed(".");
    }
    let weird = path.contains("//")
        || path.contains("/./")
        || path.starts_with("./")
        || path.ends_with('/')
        || path.ends_with("/.");
    if weird {
        Cow::Owned(pure_path_string(path))
    } else {
        Cow::Borrowed(path)
    }
}

pub(crate) fn is_test_name(name: &str) -> bool {
    name == PYTEST_CONFTEST || TEST_FILE_NAME.is_match(name)
}

pub(crate) fn is_fast_test_name(name: &str) -> bool {
    name == PYTEST_CONFTEST || ((name.contains("test") || name.contains(".spec.")) && TEST_FILE_NAME.is_match(name))
}

pub(crate) fn is_test_directory(directory: &str) -> bool {
    directory.split('/').any(holds_test_material)
}

pub(crate) fn is_cfg_test_attribute(text: &str) -> bool {
    let compact: String = text.chars().filter(|character| !character.is_whitespace()).collect();
    matches!(
        compact.as_str(),
        "#[cfg(test)]" | "#![cfg(test)]" | "#[cfg(all(test))]" | "#![cfg(all(test))]"
    ) || compact.starts_with("#[cfg(all(test,")
        || compact.starts_with("#![cfg(all(test,")
}

pub(crate) fn disk_path(base: &str, path: &str) -> PathBuf {
    let candidate = Path::new(path);
    if candidate.is_absolute() {
        candidate.to_path_buf()
    } else {
        Path::new(base).join(candidate)
    }
}

pub(crate) fn absolute_path(base: &str, path: &str) -> String {
    disk_path(base, path).to_string_lossy().into_owned()
}

pub(crate) fn sorted_names(names: &FxHashSet<String>) -> Vec<String> {
    let mut names: Vec<String> = names.iter().cloned().collect();
    names.sort_unstable();
    names
}
