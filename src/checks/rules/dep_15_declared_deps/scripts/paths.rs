use crate::checks::composition::architecture_b::common::{ends_with_ignore_ascii_case, is_declaration_name};
use crate::files::path_roles::{TEST_FILE_NAME, holds_test_material};
use crate::imports::script_imports::targets::SCRIPT_SUFFIXES;

use super::manifest::contains_ignore_ascii_case;

fn script_directory(path: &str) -> Option<&str> {
    let (directory, name) = path.rsplit_once('/').unwrap_or(("", path));
    if !SCRIPT_SUFFIXES
        .iter()
        .any(|suffix| ends_with_ignore_ascii_case(name, suffix))
        || is_declaration_name(name)
        || !name.trim_start_matches('.').contains('.')
        || contains_ignore_ascii_case(name, ".config.")
        || contains_ignore_ascii_case(name, ".stories.")
        || (name.contains("test") || name.contains("spec") || name.contains(".cy.")) && TEST_FILE_NAME.is_match(name)
    {
        return None;
    }
    let trimmed = directory.trim_end_matches('/');
    Some(if trimmed.is_empty() { directory } else { trimmed })
}

pub(super) fn eligible_paths(paths: &[String]) -> Vec<(&str, &str)> {
    let mut eligible: Vec<(&str, &str)> = paths
        .iter()
        .filter_map(|path| script_directory(path).map(|directory| (path.as_str(), directory)))
        .collect();
    eligible.sort_unstable_by(|left, right| left.0.cmp(right.0));
    eligible.dedup_by(|left, right| left.0 == right.0);
    eligible
}

pub(super) fn excluded_directory(relative_dir: &str) -> bool {
    relative_dir.split('/').any(|part| {
        part.eq_ignore_ascii_case("scripts") || part.eq_ignore_ascii_case("vite-plugins") || holds_test_material(part)
    })
}
