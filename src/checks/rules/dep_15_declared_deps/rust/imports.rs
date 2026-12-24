use std::path::Path;

use rustc_hash::{FxHashMap, FxHashSet};

use super::super::CHECK_ID;
use super::CargoDeps;
use super::cached::{collect_scoped_names, runtime_external_crates, runtime_imported_names};
use crate::checks::composition::architecture_b::common::{
    absolute_path, ends_with_ignore_ascii_case, production_text_at,
};
use crate::files::path_roles::{TEST_FILE_NAME, holds_test_material};
use crate::imports::paths::{basename, dirname};
use crate::imports::rust_imports::{RustImport, external_crates_in_imports, extract_rust_imports};
use crate::reports::findings::{Finding, Severity};
use crate::reports::outcomes::{Outcome, RustDepFacts};
use crate::syntax::{Language, parse_tree};

const SKIPPED_FILE: &str = "build.rs";
const SKIPPED_DIRS: &[&str] = &[
    "examples",
    "benches",
    "test_helpers",
    "test_util",
    "test_utils",
    "testing",
];
const SKIPPED_FILES: &[&str] = &[
    "test.rs",
    "testutil.rs",
    "test_util.rs",
    "test_utils.rs",
    "test_helpers.rs",
    "testing.rs",
    "mocks.rs",
    "mocked.rs",
];

pub(super) fn is_rust_source(path: &str) -> bool {
    let name = basename(path);
    if name.len() <= 3
        || !ends_with_ignore_ascii_case(name, ".rs")
        || name == SKIPPED_FILE
        || SKIPPED_FILES.contains(&name)
        || name.starts_with("mock_")
        || TEST_FILE_NAME.is_match(name)
        || name.contains("fixture")
    {
        return false;
    }
    !dirname(path)
        .split('/')
        .any(|part| !part.is_empty() && (SKIPPED_DIRS.contains(&part) || holds_test_material(part)))
}

fn scoped_names<'a>(tree: &tree_sitter::Tree, text: &'a str, imports: &'a [RustImport]) -> (FxHashSet<&'a str>, bool) {
    let (has_glob, mut names) = collect_scoped_names(tree, text, None);
    names.extend(imported_names(imports));
    (names, has_glob)
}

fn imported_names(imports: &[RustImport]) -> FxHashSet<&str> {
    imports
        .iter()
        .filter(|import| !import.is_mod_decl)
        .filter_map(|import| {
            let path = import.path.strip_suffix("::self").unwrap_or(&import.path);
            path.rsplit_once("::").map(|(_, leaf)| leaf)
        })
        .collect()
}

fn production_imports(text: &str, tree: &tree_sitter::Tree) -> Vec<RustImport> {
    extract_rust_imports(text, tree)
        .into_iter()
        .filter(|import| !import.in_test)
        .collect()
}

fn collect_external_findings(
    path: &str,
    directory: &str,
    externals: Vec<(usize, String)>,
    local_names: &FxHashSet<&str>,
    has_glob: bool,
    deps: &CargoDeps,
) -> Vec<Finding> {
    let mut seen = FxHashSet::default();
    let mut findings = Vec::new();
    for (line, name) in externals {
        if !seen.insert(name.clone())
            || local_names.contains(name.as_str())
            || sibling_module(directory, &name)
            || deps.own_crates.contains(&name)
        {
            continue;
        }
        let Some((severity, message)) = deps.finding_for(&name) else {
            continue;
        };
        if has_glob && severity != Severity::Error {
            continue;
        }
        findings.push(Finding::code(path, line, CHECK_ID, severity, message));
    }
    findings
}

fn file_findings(path: &str, current: &str, text: &str, deps: &CargoDeps) -> Vec<Finding> {
    if !text.contains("use") {
        return Vec::new();
    }
    let Some(tree) = parse_tree(Language::Rust, text.as_bytes()) else {
        return Vec::new();
    };
    let imports = production_imports(text, &tree);
    let externals = external_crates_in_imports(&imports);
    if externals
        .iter()
        .all(|(_, name)| deps.own_crates.contains(name) || deps.is_direct_runtime(name))
    {
        return Vec::new();
    }
    let (local_names, has_glob) = scoped_names(&tree, text, &imports);
    let directory = absolute_path(current, dirname(path));
    collect_external_findings(path, &directory, externals, &local_names, has_glob, deps)
}

fn cached_findings(
    path: &str,
    current: &str,
    imports: &[RustImport],
    dep_facts: &RustDepFacts,
    deps: &CargoDeps,
) -> Vec<Finding> {
    let prod: Vec<RustImport> = imports.iter().filter(|import| !import.in_test).cloned().collect();
    let externals = external_crates_in_imports(&prod);
    if externals
        .iter()
        .all(|(_, name)| deps.own_crates.contains(name) || deps.is_direct_runtime(name))
    {
        return Vec::new();
    }
    let mut local_names = runtime_imported_names(imports);
    local_names.extend(dep_facts.1.iter().map(String::as_str));
    let directory = absolute_path(current, dirname(path));
    collect_external_findings(path, &directory, externals, &local_names, dep_facts.0, deps)
}

fn sibling_module(directory: &str, name: &str) -> bool {
    let dir = Path::new(directory);
    dir.join(format!("{name}.rs")).is_file() || dir.join(name).is_dir()
}

pub(super) fn needs_deps(path: &str, outcomes: &FxHashMap<String, Outcome>) -> bool {
    !matches!(
        outcomes.get(path),
        Some(Outcome::Checked(c)) if runtime_external_crates(&c.rust_imports).next().is_none()
    )
}

fn cached_clear(imports: &[RustImport], deps: &CargoDeps, directory: &str) -> bool {
    let mut imported: Option<FxHashSet<&str>> = None;
    let mut siblings: FxHashMap<&str, bool> = FxHashMap::default();
    for name in runtime_external_crates(imports) {
        if deps.own_crates.contains(name) || deps.is_direct_runtime(name) {
            continue;
        }
        let leaves = imported.get_or_insert_with(|| runtime_imported_names(imports));
        if leaves.contains(name) {
            continue;
        }
        let is_sibling = *siblings.entry(name).or_insert_with(|| sibling_module(directory, name));
        if !is_sibling && deps.finding_for(name).is_some() {
            return false;
        }
    }
    true
}

pub(super) fn findings(
    path: &str,
    deps: &CargoDeps,
    current: &str,
    outcomes: &FxHashMap<String, Outcome>,
) -> Vec<Finding> {
    if let Some(Outcome::Checked(checked)) = outcomes.get(path) {
        if let Some(dep_facts) = &checked.rust_dep_facts {
            return cached_findings(path, current, &checked.rust_imports, dep_facts, deps);
        }
        let directory = absolute_path(current, dirname(path));
        if cached_clear(&checked.rust_imports, deps, &directory) {
            return Vec::new();
        }
    }
    production_text_at(current, path).map_or_else(Vec::new, |text| file_findings(path, current, &text, deps))
}
