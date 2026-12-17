use std::sync::LazyLock;

use crate::checks::definitions::{CheckLanguages, FileCheck, PathCheck};
use crate::checks::{boundaries, composition, core, testing};
use crate::syntax::Language;

static ALL_FILE_CHECKS: LazyLock<Vec<&'static FileCheck>> = LazyLock::new(|| {
    let slices: &[&[FileCheck]] = &[
        core::readability_basic::FILE_CHECKS,
        core::readability_python::FILE_CHECKS,
        core::placement::FILE_CHECKS,
        core::values::FILE_CHECKS,
        composition::oop_and_imports::FILE_CHECKS,
        composition::architecture_a::FILE_CHECKS,
        boundaries::execution_a::FILE_CHECKS,
        boundaries::execution_b::FILE_CHECKS,
        boundaries::data_flow::FILE_CHECKS,
        boundaries::backend::FILE_CHECKS,
        boundaries::frontend_a::FILE_CHECKS,
        boundaries::frontend_b::FILE_CHECKS,
        testing::suite_a::FILE_CHECKS,
        testing::suite_b::FILE_CHECKS,
    ];
    let mut out: Vec<&'static FileCheck> = slices.iter().flat_map(|s| s.iter()).collect();
    out.sort_by_key(|c| check_order(c.check_id));
    out
});

static ALL_PATH_CHECKS: LazyLock<Vec<&'static PathCheck>> = LazyLock::new(|| {
    let slices: &[&[PathCheck]] = &[
        core::clones_and_types::PATH_CHECKS,
        core::placement::PATH_CHECKS,
        composition::oop_and_imports::PATH_CHECKS,
        composition::architecture_a::PATH_CHECKS,
        composition::architecture_b::PATH_CHECKS,
        testing::suite_a::PATH_CHECKS,
        testing::suite_b::PATH_CHECKS,
    ];
    let mut out: Vec<&'static PathCheck> = slices.iter().flat_map(|s| s.iter()).collect();
    out.sort_by_key(|c| check_order(c.check_id));
    out
});

fn check_order(check_id: &str) -> (usize, usize) {
    let (prefix, num_str) = check_id.split_once('-').unwrap_or((check_id, "0"));
    let group_idx = match prefix {
        "STR" => 0,
        "DEP" => 1,
        "SAFE" => 2,
        "TEST" => 3,
        "PROJ" => 4,
        _ => 5,
    };
    (group_idx, num_str.parse::<usize>().unwrap_or(0))
}

pub fn file_checks() -> &'static [&'static FileCheck] {
    &ALL_FILE_CHECKS
}

pub fn file_checks_for(language: Language) -> Vec<&'static FileCheck> {
    ALL_FILE_CHECKS
        .iter()
        .copied()
        .filter(|c| match c.languages {
            CheckLanguages::All => true,
            CheckLanguages::PythonOnly => language == Language::Python,
            CheckLanguages::ScriptOnly => language.is_script(),
        })
        .collect()
}

pub fn path_checks() -> &'static [&'static PathCheck] {
    &ALL_PATH_CHECKS
}
